//! The shared UDP socket: sending queries and dispatching every packet that arrives.

use super::{ReceiveTag, DHT};
use crate::{
    error::DHTError,
    serde::{Krpc, MessageTag, MessageType},
};
use microvec::MicroVec;
use std::sync::Arc;
use tokio::sync::oneshot;
use uttd::url::Url;

const RECV_BUFFER_SIZE: usize = 1000;

impl DHT {
    /// Send `packet` and register it as in flight. The receiver gets the response
    /// once [`DHT::packet_landing`] sees a packet with the same transaction id.
    pub async fn packet_flight(
        &self,
        packet: Vec<u8>,
        tt: MicroVec<2>,
        tag: MessageTag,
        addr: &Url,
    ) -> Result<oneshot::Receiver<Krpc>, DHTError> {
        let (tx, rx) = oneshot::channel();
        self.in_flight
            .lock()
            .await
            .insert(tt, ReceiveTag { tag, tx });
        self.stream.send_to(&packet, addr).await?;
        Ok(rx)
    }

    /// Receive loop for the shared socket. Each packet is handled on its own task.
    pub async fn packet_landing(self: &Arc<DHT>) -> Result<(), DHTError> {
        let mut buf = vec![0u8; RECV_BUFFER_SIZE];
        loop {
            buf.resize(RECV_BUFFER_SIZE, 0);
            let Ok((size, source)) = self.stream.receive_udp_from(&mut buf).await else {
                continue;
            };
            let packet = buf[..size].to_vec();
            let dht = Arc::clone(self);
            tokio::spawn(async move {
                _ = dht.handle_packet(packet, source).await;
            });
        }
    }

    /// Route a response to the query waiting for it, or answer an incoming query.
    async fn handle_packet(&self, packet: Vec<u8>, mut source: Url) -> Result<(), DHTError> {
        let (tt, btrees) = Krpc::get_tt(packet)?;

        // bound separately so the lock is released before the awaits below
        let pending = self.in_flight.lock().await.remove(&tt);
        if let Some(rt) = pending {
            _ = rt.tx.send(Krpc::convert(btrees, Some(rt.tag))?);
            return Ok(());
        }

        dbg!("handling query");
        let krpc = Krpc::convert(btrees, None)?;
        let MessageType::Query { id, query } = krpc.message_type else {
            return Err(DHTError::UnknownMethod);
        };
        let response = self.act(krpc.transact_id, id, query, &mut source).await?;
        dbg!("responded with: {}", &response);
        // TODO: respond with errors too
        // a response gets no response, so it is not put in flight
        self.stream.send_to(&response.serialize()?, &source).await?;
        Ok(())
    }
}
