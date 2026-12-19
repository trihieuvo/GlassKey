//! `io.github.glasskey.Daemon1` D-Bus interface implementation.

use std::sync::Arc;

use zbus::message::Header;

use crate::service::Service;

pub struct DaemonInterface {
    pub service: Arc<Service>,
}

fn sender_of(header: &Header<'_>) -> zbus::fdo::Result<String> {
    header
        .sender()
        .map(ToString::to_string)
        .ok_or_else(|| zbus::fdo::Error::AccessDenied("missing sender".into()))
}

#[zbus::interface(name = "io.github.glasskey.Daemon1")]
impl DaemonInterface {
    async fn key_sequence(
        &self,
        events: Vec<(u16, bool)>,
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_of(&header)?;
        Ok(self.service.key_sequence(&sender, events).await?)
    }

    async fn release_all(&self, #[zbus(header)] header: Header<'_>) -> zbus::fdo::Result<()> {
        let sender = sender_of(&header)?;
        Ok(self.service.release_all(&sender).await?)
    }

    async fn set_input_intercept(
        &self,
        enabled: bool,
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = sender_of(&header)?;
        Ok(self.service.set_input_intercept(&sender, enabled).await?)
    }
}
