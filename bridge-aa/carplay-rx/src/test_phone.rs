//! Capture the iAP2 messages sent by a session using the production encoder.
use catplay_csm::decoder::{AsCsmPacket, CsmPacketBox, CsmPacketRegistry};
use catplay_iap2_client::{CsmClientHandle, CsmRemote, CsmSessionResult, CsmSessionStatus};
use std::sync::{Arc, Mutex};

pub struct Phone {
    remote: CsmRemote,
    replies: Mutex<Vec<Vec<u8>>>,
}

impl Phone {
    pub fn new(remote: CsmRemote) -> Arc<Self> {
        Arc::new(Self {
            remote,
            replies: Mutex::default(),
        })
    }

    pub fn take_replies(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.replies.lock().unwrap())
    }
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
        let data = CsmPacketRegistry::static_registry().encode(packet).unwrap();
        self.replies.lock().unwrap().push(data);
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
