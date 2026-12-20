#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/text.h>

#include <arpa/inet.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

namespace {

/// Thin C++ ABI shim that forwards Fcitx5 preedit/commit events to GlassKey's
/// Rust preview listener over an abstract-free Unix datagram socket.
class GlassKeyPreviewSender {
public:
    GlassKeyPreviewSender() {
        const char *runtimeDir = std::getenv("XDG_RUNTIME_DIR");
        std::string base;
        if (runtimeDir && *runtimeDir) {
            base = runtimeDir;
        } else {
            base = "/run/user/" + std::to_string(static_cast<unsigned>(::getuid()));
        }
        const std::string path = base + "/glasskey-preview.sock";
        if (path.size() >= sizeof(address_.sun_path)) {
            return;
        }
        fd_ = ::socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
        if (fd_ < 0) {
            return;
        }
        std::memset(&address_, 0, sizeof(address_));
        address_.sun_family = AF_UNIX;
        std::strncpy(address_.sun_path, path.c_str(), sizeof(address_.sun_path) - 1);
        ready_ = true;
    }

    ~GlassKeyPreviewSender() {
        if (fd_ >= 0) {
            ::close(fd_);
        }
    }

    GlassKeyPreviewSender(const GlassKeyPreviewSender &) = delete;
    GlassKeyPreviewSender &operator=(const GlassKeyPreviewSender &) = delete;

    void send(char kind, const std::string &text) {
        if (!ready_ || text.size() > 16384) {
            return;
        }
        const uint32_t len = static_cast<uint32_t>(text.size());
        const uint32_t netLen = htonl(len);
        std::vector<char> packet;
        packet.reserve(5 + text.size());
        packet.push_back(kind);
        const char *lenBytes = reinterpret_cast<const char *>(&netLen);
        packet.insert(packet.end(), lenBytes, lenBytes + sizeof(netLen));
        packet.insert(packet.end(), text.begin(), text.end());
        (void)::sendto(fd_, packet.data(), packet.size(), MSG_DONTWAIT | MSG_NOSIGNAL,
                       reinterpret_cast<const sockaddr *>(&address_), sizeof(address_));
    }

private:
    int fd_ = -1;
    bool ready_ = false;
    sockaddr_un address_{};
};

class GlassKeyBridge final : public fcitx::AddonInstance {
public:
    explicit GlassKeyBridge(fcitx::Instance *instance) : instance_(instance) {
        preedit_ = instance_->watchEvent(
            fcitx::EventType::InputContextUpdatePreedit, fcitx::EventWatcherPhase::Default,
            [this](fcitx::Event &event) {
                auto &icEvent = static_cast<fcitx::InputContextEvent &>(event);
                const auto *ic = icEvent.inputContext();
                if (!ic) {
                    return;
                }
                const auto &client = ic->inputPanel().clientPreedit();
                const auto &panel = ic->inputPanel().preedit();
                const std::string text = !client.empty() ? client.toString() : panel.toString();
                sender_.send('P', text);
            });

        commit_ = instance_->watchEvent(
            fcitx::EventType::InputContextCommitString, fcitx::EventWatcherPhase::Default,
            [this](fcitx::Event &event) {
                const auto &commitEvent = static_cast<const fcitx::CommitStringEvent &>(event);
                sender_.send('C', commitEvent.text());
            });

        commitCursor_ = instance_->watchEvent(
            fcitx::EventType::InputContextCommitStringWithCursor,
            fcitx::EventWatcherPhase::Default, [this](fcitx::Event &event) {
                const auto &commitEvent =
                    static_cast<const fcitx::CommitStringWithCursorEvent &>(event);
                sender_.send('C', commitEvent.text());
            });

        focusIn_ = instance_->watchEvent(
            fcitx::EventType::InputContextFocusIn, fcitx::EventWatcherPhase::Default,
            [this](fcitx::Event &) { sender_.send('R', ""); });
        focusOut_ = instance_->watchEvent(
            fcitx::EventType::InputContextFocusOut, fcitx::EventWatcherPhase::Default,
            [this](fcitx::Event &) { sender_.send('R', ""); });
        reset_ = instance_->watchEvent(
            fcitx::EventType::InputContextReset, fcitx::EventWatcherPhase::Default,
            [this](fcitx::Event &) { sender_.send('R', ""); });
    }

private:
    fcitx::Instance *instance_;
    GlassKeyPreviewSender sender_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> preedit_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> commit_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> commitCursor_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> focusIn_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> focusOut_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> reset_;
};

class GlassKeyBridgeFactory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new GlassKeyBridge(manager->instance());
    }
};

} // namespace

FCITX_ADDON_FACTORY(GlassKeyBridgeFactory)
