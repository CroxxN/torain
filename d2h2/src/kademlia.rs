use crate::{
    buckets::BucketTree,
    error::DHTError,
    kademlia::PrefferedNetwork::{Aelitis, Bittorrent, LibTorrent, Transmission, UTORRENT},
    serde::{
        MessageTag, MessageType, NodeInfo, PeerResponse, Peers, QueryType, ResponseType, KRPC,
    },
};
use crypto::sha1;
use std::{
    collections::{HashMap, HashSet},
    sync::{atomic::AtomicU16, Arc},
    time::{self, Duration},
};
use tokio::{
    sync::{oneshot, Mutex},
    task::JoinSet,
};
use uttd::{
    url::{Scheme::UDP, Url},
    AsyncStream, Stream,
};

// we need a few nodes to "bootstrap" our DHT table.
// pub async fn bootstrap() -> Result<(), UttdError> {
// List of other bootstrap nodes:
//
// 1. "router.bittorrent.com:6881" (alias to 2.), *PREFFERED*
// 2. "router.utorrent.com:6881",
// 3. "router.bitcomet.com:6881",
// 4. "dht.transmissionbt.com:6881",
// 5. "dht.aelitis.com:6881",

// use "udp" here, despite not requiring the scheme, to let
// our url library know that we want to create a *UDP* async stream.

const K: u8 = 8;
const ALPHA: u8 = 3;
static TT: AtomicU16 = AtomicU16::new(0);

#[derive(Debug, PartialEq)]
pub enum PrefferedNetwork {
    UTORRENT,
    Bittorrent,
    Transmission,
    Aelitis,
    LibTorrent,
}

#[derive(Debug)]
pub struct ReceiveTag {
    tag: MessageTag,
    tx: oneshot::Sender<KRPC>,
}

pub fn xor_distance(node: &[u8; 20], target: &[u8; 20]) -> [u8; 20] {
    let mut res = [0u8; 20];
    node.iter().zip(target).enumerate().for_each(|(i, (x, y))| {
        res[i] = x ^ y;
    });
    res
}

#[derive(Debug)]
pub struct DHT {
    node_id: [u8; 20],
    // TODO:
    in_flight: Mutex<HashMap<[u8; 2], ReceiveTag>>, // maybe HashMap<[u8; 2], &'a KRPC> maybe [u8; 4] or Vec<u8> or smallvec<u8>
    stream: Arc<AsyncStream>,
    table: Mutex<BucketTree>,
}

impl DHT {
    pub async fn start(network: PrefferedNetwork) -> Result<Arc<Self>, DHTError> {
        // TODO: bootstrap from file

        let node_id = Self::new_nodeid();

        let mut dht = Self {
            node_id,
            in_flight: Mutex::new(HashMap::new()),
            stream: Arc::new(AsyncStream::default_udp().await?),
            table: Mutex::new(BucketTree::new(node_id)),
        };

        dht.bootstrap(network).await?;

        let dht = Arc::new(dht);
        let dht_send = dht.clone();
        tokio::spawn(async move { dht_send.packet_landing().await });
        Ok(dht)
    }
    pub fn new_nodeid() -> [u8; 20] {
        let mut sha1_gen = sha1::Sha1::new();

        let seed = time::SystemTime::now()
            .duration_since(time::SystemTime::UNIX_EPOCH)
            .expect("System time configured wrong");
        let seed = seed.as_secs() as u32;

        let seed = (crypto::tinymt::TinyMT::rand(seed).get_u32() as u64) * (seed as u64);

        sha1_gen.append_hash(&seed.to_be_bytes());

        let id = sha1_gen.get_hash();

        id
    }

    pub fn form_tt() -> [u8; 2] {
        TT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_be_bytes()
    }

    pub async fn packet_flight(
        &self,
        packet: Vec<u8>,
        tt: [u8; 2],
        tag: MessageTag,
        addr: &Url,
    ) -> Result<oneshot::Receiver<KRPC>, DHTError> {
        let (tx, rx) = oneshot::channel();
        let rt = ReceiveTag { tag, tx };
        self.in_flight.lock().await.insert(tt, rt);
        self.stream.send_to(&packet, addr).await?;
        Ok(rx)
    }

    pub async fn packet_landing(self: &Arc<DHT>) -> Result<(), DHTError> {
        let mut res = vec![0u8; 1000];
        loop {
            res.resize(1000, 0);
            let Ok(resp_size) = self.stream.receive_udp(&mut res).await else {
                continue;
            };
            res.truncate(resp_size);
            let bytes = res.clone();
            let dht = Arc::clone(self);
            tokio::spawn(async move {
                _ = dht.handle_packet(bytes).await;
            });

            // let (tt, btrees) = KRPC::get_tt(res.clone())?;
            // let mtag = self.in_flight.lock().await.remove(&tt[0..2]);
            // let krpc_response = KRPC::convert(btrees, mtag)?;
            // if we fail to send packets, we quiety ignore it currently
            // TODO: handle errors more gracefully
        }
    }
    async fn handle_packet(&self, resp_bytes: Vec<u8>) -> Result<(), DHTError> {
        let (tt, btrees) = KRPC::get_tt(resp_bytes)?;
        let mtag;
        // so that we don't hold the lock across await calls
        {
            mtag = self.in_flight.lock().await.remove(&tt[0..2]);
        }
        let krpc_response;
        if let Some(rt) = mtag {
            // pass it back to the sender
            krpc_response = KRPC::convert(btrees, Some(rt.tag))?;
            _ = rt.tx.send(krpc_response);
            return Ok(());
        }
        krpc_response = KRPC::convert(btrees, None)?;
        match krpc_response.message_type {
            MessageType::Query { .. } => todo!(),
            _ => DHTError::UnknownMethod,
        };
        // TODO:
        Ok(())
    }

    fn ping(addr: &Url, node_id: [u8; 20]) -> Result<(), DHTError> {
        let message = MessageType::Query {
            id: node_id,
            query: QueryType::Ping,
        };

        let transact_id = Self::form_tt();
        let krpc = KRPC::new(transact_id, message);

        let mut udp = Stream::new(addr)?;

        let mut response = vec![0u8; 100];

        let size = udp.send(krpc.serialize()?.as_slice(), &mut response)?; // TODO: remove unwrap
        response.truncate(size);
        // don't need tt because we already know the message hint + we only sent one KRPC message
        let (_, btrees) = KRPC::get_tt(response)?;

        let krpc_response = KRPC::convert(btrees, Some(MessageTag::Ping))?;
        if transact_id != krpc_response.transact_id {
            return Err(DHTError::GenericError);
        }
        Ok(())
    }
    pub fn alive(node_id: [u8; 20], addr: &Url) -> Result<(), DHTError> {
        Self::ping(addr, node_id)
    }
    pub async fn bootstrap(&mut self, network: PrefferedNetwork) -> Result<(), DHTError> {
        // Use a prefrerred network, if ping fails, try other
        let base = match network {
            PrefferedNetwork::UTORRENT => "udp://router.utorrent.com:6881",
            PrefferedNetwork::Transmission => "udp://dht.transmissionbt.com:6881",
            PrefferedNetwork::Aelitis => "udp://dht.aelitis.com:6881",
            PrefferedNetwork::Bittorrent => "udp://router.bittorrent.com:6881",
            PrefferedNetwork::LibTorrent => "udp://dht.libtorrent.org:25401",
        };
        // TODO: make sure of this?
        let mut networks = vec![network];
        networks.extend([UTORRENT, Transmission, Aelitis, Bittorrent, LibTorrent]);

        let node_id = Self::new_nodeid();

        let mut base = Url::new(base)?;
        base.scheme = UDP;
        match Self::alive(self.node_id, &base) {
            Ok(_) => self.find_node(base, node_id).await?,
            Err(_) => {
                let base = Url::new("udp://dht.transmissionbt.com:6881")?;
                self.find_node(base, node_id).await?
            }
        };
        // we don't care about the result here because the return value is our own node_id
        // for bootstrap
        // let _ = self.find_node(base, node_id).await?;
        Ok(())
    }

    async fn find_node(&mut self, url: Url, id: [u8; 20]) -> Result<Vec<NodeInfo>, DHTError> {
        let mut node_queue: HashSet<[u8; 20]> = HashSet::new();
        // round one
        let mut nodes = Self::distributed_find(self.node_id, id, url).await?;

        let mut jset = JoinSet::new();

        loop {
            nodes.sort_by_key(|n| xor_distance(&n.id, &id));
            // alpha parameter
            for n in nodes.iter().take(K.into()) {
                if jset.len() >= ALPHA as usize {
                    break;
                }
                if node_queue.insert(n.id) {
                    let local_id = self.node_id;
                    let url = n.url.clone();
                    jset.spawn(async move { Self::distributed_find(local_id, id, url).await });
                }
            }
            let Some(res) = jset.join_next().await else {
                break;
            };

            let Ok(Ok(res)) = res else {
                continue;
            };

            self.table.lock().await.update(nodes.clone());

            for n in res {
                if n.id == self.node_id {
                    continue;
                }
                if n.id == id {
                    jset.abort_all();
                    // update table
                    return Ok(vec![n]);
                }
                if !nodes.iter().any(|m| m.id == n.id) {
                    nodes.push(n);
                }
            }
            // do something
        }

        nodes.sort_by_cached_key(|a| xor_distance(&a.id, &id));
        self.table.lock().await.update(nodes.clone());
        // if we didn't find the exact node, just return none. It does the job of going
        // through the nodes recursively.
        nodes.truncate(K.into());
        return Ok(nodes);
    }

    // if we just pass self.node_id as a parameter, we won't have to make the whole self Arc<>
    async fn distributed_find(
        local_id: [u8; 20],
        id: [u8; 20],
        url: Url,
    ) -> Result<Vec<NodeInfo>, DHTError> {
        let transact_id = Self::form_tt();

        let query = MessageType::Query {
            id: local_id,
            query: QueryType::FindNode { target: id },
        };

        let krpc = KRPC::new(transact_id, query).serialize()?;
        let response = krpc.as_slice();

        let mut udp_response = vec![0u8; 1000];

        let mut stream = AsyncStream::new(&url).await?;
        let size = stream.send(response, &mut udp_response).await?;
        udp_response.truncate(size);
        // don't need tt because we already know the message hint
        let (_, btrees) = KRPC::get_tt(udp_response)?;
        let krpc_response = KRPC::convert(btrees, Some(MessageTag::FindNode))?;

        match krpc_response.message_type {
            MessageType::Response {
                response: ResponseType::FindNode { nodes },
                ..
            } => Ok(nodes),
            MessageType::Error(e) => Err(e.into()),
            _ => Err(DHTError::ServerError),
        }
    }

    async fn distributed_find_peer(
        &self,
        info_hash: [u8; 20],
        addr: &Url,
    ) -> Result<oneshot::Receiver<KRPC>, DHTError> {
        let transact_id = Self::form_tt();

        let node_id = self.node_id;

        let query = MessageType::Query {
            id: node_id,
            query: QueryType::GetPeers { info_hash },
        };

        let krpc = KRPC::new(transact_id, query);
        // TODO: won't work because this makes it so that all packets have the same
        // transaction id.
        let packet = krpc.serialize()?;

        // let mut udp_response = vec![0u8; 1000];
        self.packet_flight(packet, transact_id, MessageTag::GetPeers, addr)
            .await
    }
    async fn find_peer(self: &Arc<DHT>, info_hash: [u8; 20]) -> Vec<PeerResponse> {
        let mut node_queue: HashSet<[u8; 20]> = HashSet::new();
        let mut k_nodes;
        let mut peers = Vec::new();
        {
            k_nodes = self.table.lock().await.get_kclosest(&info_hash);
        }
        let mut jset = JoinSet::new();
        // round one

        loop {
            for n in k_nodes.iter().take(K.into()) {
                if jset.len() >= ALPHA as usize {
                    break;
                }
                if node_queue.insert(n.id) {
                    let url = n.url.clone();
                    let dht = Arc::clone(self);
                    jset.spawn(async move { dht.distributed_find_peer(info_hash, &url).await });
                }
            }
            if jset.is_empty() {
                break;
            }
            while let Some(res) = jset.join_next().await {
                match res {
                    Ok(Ok(rx)) => {
                        if let Ok(Ok(packet)) =
                            tokio::time::timeout(Duration::from_secs(2), rx).await
                        {
                            match packet.message_type {
                                MessageType::Response {
                                    response: ResponseType::GetPeers { token, vals },
                                    ..
                                } => match vals {
                                    Peers::Nodes(n) => k_nodes.extend(n),
                                    Peers::Values(n) => {
                                        peers.push(PeerResponse::new(token.unwrap(), n))
                                    }
                                },
                                _ => (),
                            }
                        }
                    }
                    _ => continue,
                }
            }
            k_nodes.sort_by_key(|n| xor_distance(&n.id, &info_hash));
        }
        k_nodes.sort_by_cached_key(|a| xor_distance(&a.id, &info_hash));
        self.table.lock().await.update(k_nodes.clone());
        return peers;
    }
}

#[cfg(test)]
mod test {
    use tokio::test;

    use crate::{error::DHTError, kademlia::DHT};

    #[test]
    async fn bootstrap() -> Result<(), DHTError> {
        let dht = DHT::start(crate::kademlia::PrefferedNetwork::Bittorrent).await?;
        let tables = &dht.table.lock().await;
        dbg!(tables);
        // dbg!(tables.len());
        // let len: usize = tables
        //     .iter()
        //     .enumerate()
        //     .map(|(idx, x)| {
        //         print!("{} idx, len: {}\n", idx, x.len());
        //         x.len()
        //     })
        //     .sum();
        // dbg!(len);
        // assert!(!tables.is_empty());
        Ok(())
    }

    #[test]
    async fn find_infohash() -> Result<(), DHTError> {
        let dht = DHT::start(crate::kademlia::PrefferedNetwork::LibTorrent).await?;
        let fs = "pulpfiction.torrent";
        let torrent = torrent::torrent::Torrent::from_file(fs).unwrap();
        let tracker = torrent::tracker::TrackerParams::new(&torrent);
        let info_hash = tracker.info_hash.to_owned().try_into().unwrap();

        let peers = dht.find_peer(info_hash).await;
        assert_ne!(peers.len(), 0);
        Ok(())
    }
}
