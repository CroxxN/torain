//! Answering queries that other nodes send us.

use super::DHT;
use crate::{
    error::DHTError,
    kademlia::token::Token,
    serde::{Krpc, MessageType, Peers, QueryType, ResponseType},
};
use microvec::MicroVec;
use uttd::url::Url;

impl DHT {
    /// Build the response to `query`, which came from node `id` at `source`.
    pub(super) async fn act(
        &self,
        tt: MicroVec<2>,
        id: [u8; 20],
        query: QueryType,
        source: &mut Url,
    ) -> Result<Krpc, DHTError> {
        let (id, response) = match query {
            QueryType::Ping => (self.node_id, ResponseType::Ping),
            QueryType::FindNode { target } => {
                let nodes = self.table.lock().await.get_kclosest(&target);
                (self.node_id, ResponseType::FindNode { nodes })
            }
            QueryType::GetPeers { info_hash } => {
                let values = self.peer_contact.lock().await.get(&info_hash).cloned();
                let nodes = Some(self.table.lock().await.get_kclosest(&info_hash));
                let token = Token::get(source);
                let response = ResponseType::GetPeers {
                    token: Some(token),
                    vals: Peers { values, nodes },
                };
                (self.node_id, response)
            }
            QueryType::AnnouncePeer {
                info_hash,
                implied_port,
                port,
                token,
            } => {
                if !implied_port {
                    source.set_port(port);
                }
                self.peer_contact
                    .lock()
                    .await
                    .entry(info_hash)
                    .or_default()
                    .push(source.clone());
                (self.node_id, ResponseType::AnnouncePeer)
            }
        };
        Ok(Krpc::new(tt, MessageType::Response { id, response }))
    }
}
