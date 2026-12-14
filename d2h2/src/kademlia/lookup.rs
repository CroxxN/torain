//! Bootstrapping and iterative lookups (`ping`, `find_node`, `get_peers`).

use super::{xor_distance, PrefferedNetwork, ALPHA, DHT, K};
use crate::{
    error::DHTError,
    serde::{Krpc, MessageTag, MessageType, NodeInfo, PeerResponse, QueryType, ResponseType},
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{sync::oneshot, task::JoinSet};
use uttd::{
    url::{Scheme::UDP, Url},
    AsyncStream,
};

const FALLBACK_BOOTSTRAP: &str = "udp://dht.transmissionbt.com:6881";
/// How long `find_peer` waits for each `get_peers` response.
const GET_PEERS_TIMEOUT: Duration = Duration::from_secs(2);

impl DHT {
    pub async fn alive(node_id: [u8; 20], addr: &Url) -> Result<(), DHTError> {
        Self::ping(addr, node_id).await
    }

    async fn ping(addr: &Url, node_id: [u8; 20]) -> Result<(), DHTError> {
        let transact_id = Self::form_tt();
        let query = MessageType::Query {
            id: node_id,
            query: QueryType::Ping,
        };
        let packet = Krpc::new(transact_id.clone(), query).serialize()?;

        let mut udp = AsyncStream::new(addr).await?;
        let mut response = vec![0u8; 100];
        let size = udp.send(&packet, &mut response).await?;
        response.truncate(size);

        // one query on its own socket, so the tag is known
        let (_, btrees) = Krpc::get_tt(response)?;
        let krpc = Krpc::convert(btrees, Some(MessageTag::Ping))?;
        if transact_id != krpc.transact_id {
            return Err(DHTError::GenericError);
        }
        Ok(())
    }

    /// Fill the routing table by looking up a random id through the preferred
    /// router, or through the Transmission router if that one does not answer.
    // TODO: make use of a bunch of bootstrap hosts
    pub(super) async fn bootstrap(&mut self, network: PrefferedNetwork) -> Result<(), DHTError> {
        let mut base = Url::new(network.bootstrap_url())?;
        base.scheme = UDP;
        if Self::alive(self.node_id, &base).await.is_err() {
            base = Url::new(FALLBACK_BOOTSTRAP)?;
        }
        // only the table updates made along the way matter, not the result
        let target = Self::new_nodeid();
        self.find_node(base, target).await?;
        Ok(())
    }

    /// Iterative `find_node` for `id`, starting from `url`. Returns the node itself
    /// if found, otherwise the K closest nodes seen.
    async fn find_node(&mut self, url: Url, id: [u8; 20]) -> Result<Vec<NodeInfo>, DHTError> {
        let mut queried: HashSet<[u8; 20]> = HashSet::new();
        let mut nodes = Self::distributed_find(self.node_id, id, url).await?;
        let mut jset = JoinSet::new();

        loop {
            nodes.sort_by_key(|n| xor_distance(&n.id, &id));
            for n in nodes.iter().take(K) {
                if jset.len() >= ALPHA {
                    break;
                }
                if queried.insert(n.id) {
                    let (local_id, url) = (self.node_id, n.url.clone());
                    jset.spawn(async move { Self::distributed_find(local_id, id, url).await });
                }
            }

            let Some(res) = jset.join_next().await else {
                break;
            };
            let Ok(Ok(found)) = res else {
                continue;
            };

            self.table.lock().await.update(nodes.clone());

            for n in found {
                if n.id == self.node_id {
                    continue;
                }
                if n.id == id {
                    jset.abort_all();
                    return Ok(vec![n]);
                }
                if !nodes.iter().any(|m| m.id == n.id) {
                    nodes.push(n);
                }
            }
        }

        nodes.sort_by_cached_key(|n| xor_distance(&n.id, &id));
        self.table.lock().await.update(nodes.clone());
        nodes.truncate(K);
        Ok(nodes)
    }

    /// One `find_node` query on its own socket. Takes `local_id` instead of `&self`
    /// so it can be spawned without `self` being in an `Arc`.
    async fn distributed_find(
        local_id: [u8; 20],
        id: [u8; 20],
        url: Url,
    ) -> Result<Vec<NodeInfo>, DHTError> {
        let query = MessageType::Query {
            id: local_id,
            query: QueryType::FindNode { target: id },
        };
        let packet = Krpc::new(Self::form_tt(), query).serialize()?;

        let mut stream = AsyncStream::new(&url).await?;
        let mut response = vec![0u8; 1000];
        let size = stream.send(&packet, &mut response).await?;
        response.truncate(size);

        // one query on its own socket, so the tag is known
        let (_, btrees) = Krpc::get_tt(response)?;
        match Krpc::convert(btrees, Some(MessageTag::FindNode))?.message_type {
            MessageType::Response {
                response: ResponseType::FindNode { nodes },
                ..
            } => Ok(nodes),
            MessageType::Error(e) => Err(e.into()),
            _ => Err(DHTError::ServerError),
        }
    }

    /// Send one `get_peers` query on the shared socket.
    async fn distributed_find_peer(
        &self,
        info_hash: [u8; 20],
        addr: &Url,
    ) -> Result<oneshot::Receiver<Krpc>, DHTError> {
        let transact_id = Self::form_tt();
        let query = MessageType::Query {
            id: self.node_id,
            query: QueryType::GetPeers { info_hash },
        };
        let packet = Krpc::new(transact_id.clone(), query).serialize()?;

        self.packet_flight(packet, transact_id, MessageTag::GetPeers, addr)
            .await
    }

    /// Iterative `get_peers` lookup for `info_hash`, starting from the closest
    /// nodes in the routing table.
    pub async fn find_peer(self: &Arc<DHT>, info_hash: [u8; 20]) -> Vec<PeerResponse> {
        let mut queried: HashSet<[u8; 20]> = HashSet::new();
        let mut peers = Vec::new();
        let mut k_nodes = self.table.lock().await.get_kclosest(&info_hash);
        let mut jset = JoinSet::new();

        loop {
            for n in k_nodes.iter().take(K) {
                if jset.len() >= ALPHA {
                    break;
                }
                if queried.insert(n.id) {
                    let (dht, url) = (Arc::clone(self), n.url.clone());
                    jset.spawn(async move { dht.distributed_find_peer(info_hash, &url).await });
                }
            }
            if jset.is_empty() {
                break;
            }

            while let Some(res) = jset.join_next().await {
                let Ok(Ok(rx)) = res else {
                    continue;
                };
                let Ok(Ok(packet)) = tokio::time::timeout(GET_PEERS_TIMEOUT, rx).await else {
                    continue;
                };
                let MessageType::Response {
                    response: ResponseType::GetPeers { token, vals },
                    ..
                } = packet.message_type
                else {
                    continue;
                };
                if let Some(nodes) = vals.nodes {
                    k_nodes.extend(nodes);
                }
                if let Some(values) = vals.values {
                    // a response carrying values must carry a token
                    peers.push(PeerResponse::new(token.unwrap(), values));
                }
            }
            k_nodes.sort_by_key(|n| xor_distance(&n.id, &info_hash));
        }

        k_nodes.sort_by_cached_key(|n| xor_distance(&n.id, &info_hash));
        self.table.lock().await.update(k_nodes.clone());
        peers
    }
}
