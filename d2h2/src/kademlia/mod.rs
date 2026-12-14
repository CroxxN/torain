//! Kademlia DHT node (BEP 5).
//!
//! - `mod.rs`: the [`DHT`] state, construction and shared helpers
//! - `transport.rs`: the shared UDP socket, outgoing queries and incoming packet dispatch
//! - `server.rs`: answering queries sent to us by other nodes
//! - `lookup.rs`: bootstrapping and iterative `find_node` / `get_peers` lookups

mod lookup;
mod server;
mod token;
mod transport;

use crate::{buckets::BucketTree, error::DHTError, serde::Krpc, serde::MessageTag};
use crypto::{sha1, tinymt::TinyMT};
use microvec::MicroVec;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc,
    },
    time::SystemTime,
};
use tokio::{
    fs,
    sync::{oneshot, Mutex},
};
use uttd::{url::Url, AsyncStream};

/// Bucket size: max nodes per k-bucket, and how many closest nodes a lookup keeps.
const K: usize = 8;
/// Lookup concurrency: max queries in flight at once.
const ALPHA: usize = 3;

/// Source of transaction ids for outgoing queries.
static TT: AtomicU16 = AtomicU16::new(0);

/// Bootstrap router to join the network through.
#[derive(Debug, PartialEq)]
pub enum PrefferedNetwork {
    UTORRENT,
    Bittorrent,
    Transmission,
    Aelitis,
    LibTorrent,
}

impl PrefferedNetwork {
    /// The scheme is "udp" so that `Url` creates a UDP stream.
    fn bootstrap_url(&self) -> &'static str {
        match self {
            Self::UTORRENT => "udp://router.utorrent.com:6881",
            Self::Transmission => "udp://dht.transmissionbt.com:6881",
            Self::Aelitis => "udp://dht.aelitis.com:6881",
            Self::Bittorrent => "udp://router.bittorrent.com:6881",
            Self::LibTorrent => "udp://dht.libtorrent.org:25401",
        }
    }
}

/// An outgoing query waiting for its response.
#[derive(Debug)]
pub struct ReceiveTag {
    /// What was asked, needed to decode the response.
    tag: MessageTag,
    tx: oneshot::Sender<Krpc>,
}

pub fn xor_distance(node: &[u8; 20], target: &[u8; 20]) -> [u8; 20] {
    std::array::from_fn(|i| node[i] ^ target[i])
}

#[derive(Debug)]
pub struct DHT {
    node_id: [u8; 20],
    /// Outgoing queries keyed by transaction id.
    in_flight: Mutex<HashMap<MicroVec<2>, ReceiveTag>>,
    // TODO: maybe this doesn't need to be Arc
    stream: Arc<AsyncStream>,
    table: Mutex<BucketTree>,
    /// Peers announced to us, keyed by info hash.
    peer_contact: Mutex<HashMap<[u8; 20], Vec<Url>>>,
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
            peer_contact: Mutex::new(HashMap::new()),
        };

        dht.bootstrap(network).await?;

        let dht = Arc::new(dht);
        let listener = Arc::clone(&dht);
        tokio::spawn(async move { listener.packet_landing().await });
        Ok(dht)
    }

    pub async fn save(self) {
        // TODO: implement serializing Routing Table to file
        let _fs = fs::write("~/.torain/DHTTable", "");
    }

    pub fn new_nodeid() -> [u8; 20] {
        let seed = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("System time configured wrong")
            .as_secs() as u32;
        let seed = (TinyMT::rand(seed).get_u32() as u64) * (seed as u64);

        let mut sha1_gen = sha1::Sha1::new();
        sha1_gen.append_hash(&seed.to_be_bytes());
        sha1_gen.get_hash()
    }

    /// Next transaction id for an outgoing query.
    pub fn form_tt() -> MicroVec<2> {
        MicroVec::from(TT.fetch_add(1, Ordering::Relaxed).to_be_bytes())
    }
}

#[cfg(test)]
mod test {
    use tokio::test;

    use crate::{
        error::DHTError,
        kademlia::{PrefferedNetwork, DHT},
    };

    #[test]
    async fn bootstrap() -> Result<(), DHTError> {
        let dht = DHT::start(PrefferedNetwork::Bittorrent).await?;
        _ = dht.table.lock().await;
        Ok(())
    }

    #[test]
    async fn find_infohash() -> Result<(), DHTError> {
        let dht = DHT::start(PrefferedNetwork::LibTorrent).await?;
        dbg!(&dht.table.lock().await);
        let fs = "pulpfiction.torrent";
        let torrent = torrent::torrent::Torrent::from_file(fs).unwrap();
        let tracker = torrent::tracker::TrackerParams::new(&torrent);
        let info_hash = tracker.info_hash.to_owned().try_into().unwrap();

        let peers = dht.find_peer(info_hash).await;
        assert_ne!(peers.len(), 0);
        Ok(())
    }
}
