use std::{collections::VecDeque, time::SystemTime};

use crate::{kademlia::DHT, serde::NodeInfo};

const K: usize = 8;

fn bit_xor(a: &[u8; 20], b: &[u8; 20]) -> [u8; 20] {
    let mut res = [0u8; 20];
    a.iter()
        .zip(b)
        .enumerate()
        .for_each(|(idx, (x, y))| res[idx] = x ^ y);
    res
}

#[derive(Debug, PartialEq)]
pub struct BucketTree {
    parent: Box<BucketTreeNodes>,
    self_id: [u8; 20],
}
#[derive(Debug, PartialEq)]
pub struct BucketTreeNodes {
    left: Option<Box<BucketTreeNodes>>,
    right: Option<Box<BucketTreeNodes>>,
    value: Option<Bucket>, // leaf
}

#[derive(Debug, PartialEq, Clone)]
pub struct Bucket {
    prefix: [u8; 20],
    depth: u8,
    nodes: VecDeque<NodeInfo>,
    last_updated: SystemTime,
}

impl Bucket {
    pub fn new() -> Self {
        let now = SystemTime::now();
        Self {
            prefix: [0u8; 20],
            depth: 0,
            nodes: VecDeque::new(),
            last_updated: now,
        }
    }
    pub fn insert(&mut self, node: NodeInfo, node_id: [u8; 20]) -> bool {
        if let Some(idx) = self.nodes.iter().position(|x| x.id == node.id) {
            self.nodes.remove(idx);
            self.nodes.push_back(node);
            self.last_updated = SystemTime::now();
            return true;
        }
        if self.nodes.len() < K {
            self.nodes.push_back(node);
            self.last_updated = SystemTime::now();
            return true;
        }
        if let Err(_) = DHT::alive(node_id, &self.nodes[0].url) {
            self.nodes.pop_front();
            self.nodes.push_back(node);
            self.last_updated = SystemTime::now();
            return true;
        }
        return false;
    }
    pub fn in_range(&self, id: &[u8; 20]) -> bool {
        let idx = (self.depth / 8) as usize;
        if self.prefix[..idx] != id[..idx] {
            return false;
        }
        let rem = self.depth % 8;
        if rem == 0 {
            return true;
        }
        let mask = 0xffu8 << (8 - rem);
        (self.prefix[idx] & mask) == (id[idx] & mask)
    }
    fn is_in_range(depth: u8, id: &[u8; 20]) -> bool {
        (id[(depth / 8) as usize] & (0x80 >> (depth % 8))) != 0
    }

    pub fn split(self) -> (Self, Self) {
        if self.depth >= 160 {
            panic!("More depth than can handle");
        }
        let mut new_pref = self.prefix;
        new_pref[(self.depth / 8) as usize] |= 0x80 >> (self.depth % 8);

        let (new, prev): (VecDeque<_>, VecDeque<_>) = self
            .nodes
            .into_iter()
            .partition(|x| Self::is_in_range(self.depth, &x.id));
        (
            Self {
                prefix: self.prefix,
                depth: self.depth + 1,
                nodes: prev,
                last_updated: self.last_updated,
            },
            Self {
                prefix: new_pref,
                depth: self.depth + 1,
                nodes: new,
                last_updated: self.last_updated,
            },
        )
    }
}

impl BucketTreeNodes {
    pub fn new() -> Self {
        Self {
            left: None,
            right: None,
            value: Some(Bucket::new()),
        }
    }
    pub fn from_value(value: Bucket) -> Self {
        Self {
            left: None,
            right: None,
            value: Some(value),
        }
    }
    pub fn insert(&mut self, node: NodeInfo, local_id: &[u8; 20], depth: u8) -> bool {
        // internal node: walk down by the id's bit
        if self.value.is_none() {
            let child = if Bucket::is_in_range(depth, &node.id) {
                &mut self.right
            } else {
                &mut self.left
            };
            return child.as_mut().unwrap().insert(node, local_id, depth + 1);
        }

        // leaf
        let bucket = self.value.as_mut().unwrap();
        let already_present = bucket.nodes.iter().any(|n| n.id == node.id);
        if already_present || bucket.nodes.len() < K || !bucket.in_range(local_id) {
            return bucket.insert(node, *local_id); // normal path: update / append / ping-evict
        }

        // full + covers our id -> split, then retry from this (now internal) node
        let (l, r) = self.value.take().unwrap().split();
        self.left = Some(Box::new(BucketTreeNodes::from_value(l)));
        self.right = Some(Box::new(BucketTreeNodes::from_value(r)));
        self.insert(node, local_id, depth) // recursion handles repeated splits
    }
    // find bucket for an id, it maybe that the bucket already contains the id
    pub fn find_bucket(&mut self, id: &[u8; 20], depth: u8) -> &mut Bucket {
        match &mut self.value {
            Some(b) => b,
            None => {
                let bit = id[(depth / 8) as usize] & (0x80 >> (depth % 8)) != 0;
                let child = if bit {
                    self.right.as_mut()
                } else {
                    self.left.as_mut()
                };
                child.unwrap().find_bucket(id, depth + 1)
            }
        }
    }
    pub fn get_parent(&mut self, id: &[u8; 20]) -> Option<&mut BucketTreeNodes> {
        if let Some(b) = &mut self.value {
            if b.in_range(id) {
                return Some(self);
            }
        }
        if let Some(l) = &mut self.left {
            if let Some(n) = l.get_parent(id) {
                return Some(n);
            }
        }
        if let Some(r) = &mut self.right {
            return r.get_parent(id);
        }

        return None;
    }
}

impl BucketTree {
    pub fn new(self_id: [u8; 20]) -> Self {
        Self {
            self_id,
            parent: Box::new(BucketTreeNodes::new()),
        }
    }
    // basically changing parent
    pub fn insert(&mut self, node: NodeInfo) {
        let local_id = self.self_id;
        self.parent.insert(node, &local_id, 0);
    }

    pub fn update(&mut self, nodes: Vec<NodeInfo>) {
        for n in nodes {
            self.insert(n);
        }
    }

    pub fn refresh_table() {
        todo!()
    }

    // basically a BST search algorithm, but we search for K-closest, instead of just a single value
    // inefficient, but we just collect all the nodes in the tree, sort by id, and return K nodes
    // maybe more sophisticated algorithm
    pub fn get_kclosest(&self, node: &[u8; 20]) -> Vec<NodeInfo> {
        let mut nodes = Vec::new();
        let mut queue = VecDeque::new();
        let current = &self.parent;
        queue.push_back(current);

        while let Some(curr) = queue.pop_front() {
            if let Some(v) = &curr.value {
                nodes.extend(&v.nodes);
            }
            if let Some(v) = &curr.left {
                queue.push_back(v);
            }
            if let Some(v) = &curr.right {
                queue.push_back(v);
            }
        }

        nodes.sort_by_key(|nk| bit_xor(&nk.id, node));
        nodes.truncate(K);

        nodes.into_iter().cloned().collect()
    }
}

#[cfg(test)]
mod test {
    use uttd::url::Url;

    use crate::{buckets::BucketTree, kademlia::DHT, serde::NodeInfo};

    #[test]
    fn tables() {
        let node_id = DHT::new_nodeid();
        let mut b = BucketTree::new(node_id);
        let n_info = NodeInfo {
            id: [0u8; 20],
            url: Url::new("udp://127.0.0.1:6889").unwrap(),
        };
        let n_info2 = NodeInfo {
            id: [1u8; 20],
            url: Url::new("udp://127.1.1.1:6969").unwrap(),
        };
        let n_info3 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info4 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info5 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info6 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info7 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info8 = NodeInfo {
            id: [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        let n_info9 = NodeInfo {
            id: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1],
            url: Url::new("udp://127.0.0.1:6881").unwrap(),
        };
        b.insert(n_info);
        b.insert(n_info2.clone());
        b.insert(n_info3);
        b.insert(n_info4);
        b.insert(n_info5);
        b.insert(n_info6);
        b.insert(n_info7);
        b.insert(n_info8);
        b.insert(n_info9);

        let closest = b.get_kclosest(&n_info2.id);
        assert_eq!(closest[0].id, n_info2.id);
    }
}
