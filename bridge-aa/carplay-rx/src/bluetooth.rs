//! Bluetooth is the setup transport. Only IP projection needs a car display.
use catplay_bt::{BluezManager, BluezResult};
use catplay_util::{AbortOnDropHandle, spawn};
use macaddr::MacAddr6;
use std::{path::Path, time::Duration};

const ADAPTER: &str = "hci0";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Setup {
    Hidden,
    Pairing,
    BeforeDisplay,
}

impl Setup {
    pub fn for_state(profile: bool, maintenance: bool, projecting: bool, display: bool) -> Self {
        if !profile || maintenance || projecting {
            Self::Hidden
        } else if display {
            Self::Pairing
        } else {
            Self::BeforeDisplay
        }
    }
}

// BlueZ keeps adapter properties after dropping the D-Bus client. Hide on
// startup, before stopping the agent, and on partial activation failures.
async fn hide(bt: &BluezManager) -> BluezResult<()> {
    let discovery = bt.set_discoverable(ADAPTER, false).await;
    let pairing = bt.set_pairable(ADAPTER, false).await;
    discovery.and(pairing)
}

pub struct Discovery {
    agent: BluezManager,
    // A failed D-Bus call can leave only one of the two properties changed.
    visible: Option<bool>,
    cached: Option<MacAddr6>,
    reconnect: Option<AbortOnDropHandle<()>>,
}

impl Discovery {
    pub async fn start(last_peer: &Path) -> BluezResult<Self> {
        let mut agent = BluezManager::new();
        agent.set_powered(ADAPTER, true).await?;
        hide(&agent).await?;
        agent.register_pin_agent().await?;
        eprintln!("BT_AGENT_READY");
        let cached = std::fs::read_to_string(last_peer)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        Ok(Self {
            agent,
            visible: Some(false),
            cached,
            reconnect: None,
        })
    }

    pub async fn update(&mut self, setup: Setup) -> BluezResult<()> {
        if !self.agent.is_pin_agent_active() {
            eprintln!("BT_AGENT_RELEASED");
            return Err(catplay_bt::BluezError::Value(
                "pairing agent released".into(),
            ));
        }
        if setup != Setup::BeforeDisplay {
            self.reconnect.take();
        }
        if setup == Setup::Pairing {
            // The projection server now owns normal reconnects.
            self.cached = None;
        }
        let available = setup != Setup::Hidden;
        if !available {
            if let Some(request) = self.agent.get_pairing_request() {
                request.reject();
                eprintln!("BT_PAIR_REJECTED");
            }
            if self.visible != Some(false) {
                self.visible = None;
                hide(&self.agent).await?;
                self.visible = Some(false);
                eprintln!("BT_HIDDEN");
            }
            return Ok(());
        }
        if self.visible != Some(true) {
            self.visible = None;
            self.agent.set_pairable(ADAPTER, true).await?;
            self.agent.set_discoverable(ADAPTER, true).await?;
            self.visible = Some(true);
            eprintln!("BT_DISCOVERABLE");
        }
        if let Some(request) = self.agent.get_pairing_request() {
            self.cached = None;
            self.reconnect.take();
            request.accept();
            eprintln!("BT_PAIR_ACCEPTED");
        }

        // One bounded iAP2 connection for the last trusted phone. No Bonjour
        // invitation, display session or repeated Bluetooth paging on the bench.
        if let Some(peer) = self.cached.take() {
            self.reconnect = Some(spawn(async move {
                let bt = BluezManager::new();
                let attempt = bt.reconnect_trusted_iap2(ADAPTER, peer);
                match tokio::time::timeout(Duration::from_secs(5), attempt).await {
                    Ok(Ok(true)) => eprintln!("BT_RECONNECT_OK"),
                    Ok(Ok(false)) => eprintln!("BT_RECONNECT_SKIPPED"),
                    _ => eprintln!("BT_RECONNECT_FAILED"),
                }
            }));
        }
        Ok(())
    }

    pub async fn stop(&mut self) {
        self.reconnect.take();
        if hide(&self.agent).await.is_err() {
            eprintln!("BT_HIDE_FAILED");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catplay_carplay_rx_gadget::{CarPlayServerSession, CarPlaySessionIdentity};
    use catplay_csm::decoder::{AsCsmPacket, CsmPacketBox};
    use catplay_csm::msg::{
        AccessoryWiFiConfigurationInformation, RequestAccessoryWiFiConfigurationInformation,
    };
    use catplay_iap2_client::{
        CsmClientHandle, CsmRemote, CsmSession, CsmSessionResult, CsmSessionStatus,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn discovery_requires_services_but_never_a_display() {
        for display in [false, true] {
            assert_eq!(
                Setup::for_state(false, false, false, display),
                Setup::Hidden
            );
            assert_eq!(Setup::for_state(true, true, false, display), Setup::Hidden);
            assert_eq!(Setup::for_state(true, false, true, display), Setup::Hidden);
        }
        assert_eq!(
            Setup::for_state(true, false, false, false),
            Setup::BeforeDisplay
        );
        assert_eq!(Setup::for_state(true, false, false, true), Setup::Pairing);
    }

    struct Phone {
        remote: CsmRemote,
        replies: Mutex<Vec<AccessoryWiFiConfigurationInformation>>,
    }

    impl CsmClientHandle for Phone {
        fn disconnect(&self) {
            unreachable!()
        }
        fn is_server(&self) -> bool {
            false
        }
        fn is_closed(&self) -> bool {
            false
        }
        fn is_downgrade(&self) -> bool {
            false
        }
        fn is_writable(&self) -> bool {
            true
        }
        fn remote(&self) -> &CsmRemote {
            &self.remote
        }
        fn status(&self) -> CsmSessionStatus {
            CsmSessionStatus::Writable
        }
        fn send(&self, packet: &dyn AsCsmPacket) -> CsmSessionResult<()> {
            self.replies.lock().unwrap().push(
                packet
                    .as_csm()
                    .cast::<AccessoryWiFiConfigurationInformation>()
                    .unwrap()
                    .clone(),
            );
            Ok(())
        }
        fn send_all(&self, _: &[CsmPacketBox]) -> CsmSessionResult<()> {
            unreachable!()
        }
        fn send_file_reserve(&self) -> Option<u8> {
            None
        }
        fn send_file(&self, _: u8, _: u16, _: &[u8], _: Vec<u8>) {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn bluetooth_wifi_reply_is_phone_initiated_without_projection() {
        let local = MacAddr6::new(2, 0, 0, 0, 0, 1);
        let phone = Arc::new(Phone {
            remote: CsmRemote::bluetooth(MacAddr6::new(2, 0, 0, 0, 0, 2), local),
            replies: Mutex::default(),
        });
        let identity = CarPlaySessionIdentity {
            bt_mac: Some(local),
            wifi_ssid: Some("Test AP".into()),
            wifi_passphrase: Some("test-only".into()),
            wifi_is_wpa: true,
            wifi_channel: Some(36),
            ..Default::default()
        };
        let (mut session, _, _) = CarPlayServerSession::new(None, identity);
        session.start(phone.clone()).await.unwrap();
        assert!(phone.replies.lock().unwrap().is_empty());
        session
            .respond(
                RequestAccessoryWiFiConfigurationInformation::default().into(),
                phone.clone(),
            )
            .await
            .unwrap();
        let replies = phone.replies.lock().unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].wifi_ssid, "Test AP");
        assert_eq!(replies[0].passphrase.as_deref(), Some("test-only"));
        assert_eq!(replies[0].channel, Some(36));
    }
}
