use std::collections::BTreeMap;

use bencode::bencode::BTypes;
use microvec::MicroVec;
use uttd::url::{Scheme, Url};

use crate::error::{self, Keys, SerdeError};

#[derive(Debug, PartialEq, Clone)]
pub struct Krpc {
    // according to the bittorrent specification, transact id should be 2-bytes
    // however, in many real world implementations, the size varies
    pub transact_id: MicroVec<2>,
    pub message_type: MessageType,
}

#[derive(Debug, PartialEq, Clone)]
pub enum MessageType {
    Query {
        id: [u8; 20],
        query: QueryType,
    },
    Response {
        id: [u8; 20],
        response: ResponseType,
    },
    Error(KrpcError),
}

// Empty tags. Makes life easier to decode responses
#[derive(Debug, PartialEq, Copy, Clone)]
pub enum MessageTag {
    Ping,
    FindNode,
    GetPeers,
    AnnouncePeer,
}

#[derive(Debug, PartialEq, Clone)]
pub enum QueryType {
    Ping,
    FindNode {
        target: [u8; 20],
    },
    GetPeers {
        info_hash: [u8; 20],
    },
    AnnouncePeer {
        implied_port: bool,
        info_hash: [u8; 20],
        port: u16,
        token: MicroVec<8>, // make a variable length holder for token
    },
}

#[derive(Debug, PartialEq, Clone)]
pub enum ResponseType {
    Ping,
    FindNode {
        nodes: Vec<NodeInfo>,
    },
    GetPeers {
        token: Option<MicroVec<8>>, // though the BEP 005 says token is required, that's not the case practically. Many nodes don't treat the token like optional
        vals: Peers,
    },
    AnnouncePeer,
}

// TODO: nodes can return  both values & nodes. process both
#[derive(Debug, PartialEq, Clone)]
pub struct Peers {
    pub values: Option<Vec<Url>>,
    pub nodes: Option<Vec<NodeInfo>>,
}

#[derive(Debug, PartialEq, Clone, Eq, Hash, PartialOrd, Ord)]
// this can become Copy
pub struct NodeInfo {
    pub id: [u8; 20],
    pub url: Url,
}

#[derive(Debug, PartialEq)]
pub struct PeerResponse {
    token: MicroVec<8>,
    peer: Vec<Url>,
}

impl PeerResponse {
    pub fn new(token: MicroVec<8>, peer: Vec<Url>) -> Self {
        Self { token, peer }
    }
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum KrpcError {
    GenericError,
    ServerError,
    ProtocError,
    UnknownMethod,
}
impl KrpcError {
    pub fn error_code(&self) -> u32 {
        match self {
            Self::GenericError => 201,
            Self::ServerError => 202,
            Self::ProtocError => 203,
            Self::UnknownMethod => 204,
        }
    }
    pub fn error_message(&self) -> String {
        match self {
            Self::GenericError => "A Generic Error Occured".into(),
            Self::ServerError => "A Server Error Occured".into(),
            Self::ProtocError => "Malformed Packet Detected".into(),
            Self::UnknownMethod => "Unknown argument or method".into(),
        }
    }
}

impl Krpc {
    pub fn new(transaction_id: MicroVec<2>, method: MessageType) -> Self {
        Self {
            transact_id: transaction_id,
            message_type: method,
        }
    }
    pub fn serialize(self) -> Result<Vec<u8>, SerdeError> {
        let btrees = self.btrees()?;
        Ok(bencode::benencode::ser(&btrees))
    }

    fn btrees(self) -> Result<BTypes, SerdeError> {
        match self.message_type {
            MessageType::Query { id, query } => Self::query_btrees(self.transact_id, id, query),
            MessageType::Response { id, response } => {
                Self::response_btrees(self.transact_id, id, response)
            }
            MessageType::Error(error) => Self::error_btrees(self.transact_id, error),
        }
    }

    fn query_btrees(
        tid: MicroVec<2>,
        id: [u8; 20],
        query: QueryType,
    ) -> Result<BTypes, SerdeError> {
        let mut outer_args: BTreeMap<String, BTypes> = BTreeMap::new();
        let mut inner_args = BTreeMap::new();

        let q_name: Vec<u8>;

        inner_args.insert("id".into(), BTypes::BSTRING(id.into()));
        outer_args.insert("y".into(), BTypes::BSTRING(b"q".into()));

        match query {
            QueryType::Ping => q_name = "ping".into(),
            QueryType::FindNode { target } => {
                q_name = "find_node".into();
                inner_args.insert("target".into(), BTypes::BSTRING(target.to_vec()));
            }
            QueryType::GetPeers { info_hash } => {
                q_name = "get_peers".into();
                inner_args.insert("info_hash".into(), BTypes::BSTRING(info_hash.to_vec()));
            }
            // remove clones
            QueryType::AnnouncePeer {
                implied_port,
                info_hash,
                port,
                token,
            } => {
                q_name = "announce_peer".into();
                inner_args.insert("implied_port".into(), BTypes::INT(implied_port.into()));
                inner_args.insert("info_hash".into(), BTypes::BSTRING(info_hash.to_vec()));
                inner_args.insert("port".into(), BTypes::INT(port.into()));
                inner_args.insert("token".into(), BTypes::BSTRING(token.to_vec()));
            }
        }

        outer_args.insert("q".into(), BTypes::BSTRING(q_name));
        outer_args.insert("a".into(), BTypes::DICT(inner_args));
        outer_args.insert("t".into(), BTypes::BSTRING(tid.into()));

        Ok(BTypes::DICT(outer_args))
    }
    fn response_btrees(
        tid: MicroVec<2>,
        id: [u8; 20],
        response: ResponseType,
    ) -> Result<BTypes, SerdeError> {
        let mut outer_args: BTreeMap<String, BTypes> = BTreeMap::new();
        let mut inner_args = BTreeMap::new();

        inner_args.insert("id".into(), BTypes::BSTRING(id.into()));
        outer_args.insert("y".into(), BTypes::BSTRING(b"r".into()));

        match response {
            ResponseType::Ping | ResponseType::AnnouncePeer => (),
            ResponseType::FindNode { nodes } => {
                let mut ip_node = Vec::new();
                for node_info in nodes.into_iter() {
                    ip_node.extend_from_slice(&node_info.id);
                    ip_node.extend_from_slice(node_info.url.to_bytes()?.as_slice());
                }
                inner_args.insert("nodes".into(), BTypes::BSTRING(ip_node));
            }
            ResponseType::GetPeers { token, vals } => {
                if let Some(n) = vals.nodes {
                    let mut ip_node = Vec::new();
                    for node_info in n.into_iter() {
                        ip_node.extend_from_slice(&node_info.id);
                        ip_node.extend_from_slice(node_info.url.to_bytes()?.as_slice());
                    }
                    inner_args.insert("nodes".into(), BTypes::BSTRING(ip_node));
                }
                if let Some(v) = vals.values {
                    let ip_node = v
                        .into_iter()
                        .map(|url| -> Result<_, SerdeError> {
                            Ok(BTypes::BSTRING(url.to_bytes()?))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    inner_args.insert("values".into(), BTypes::LIST(ip_node));
                }
                if let Some(t) = token {
                    inner_args.insert("token".into(), BTypes::BSTRING(t.into()));
                }
            }
        }

        outer_args.insert("r".into(), BTypes::DICT(inner_args));
        outer_args.insert("t".into(), BTypes::BSTRING(tid.into()));
        Ok(BTypes::DICT(outer_args))
    }
    fn error_btrees(tid: MicroVec<2>, e: KrpcError) -> Result<BTypes, SerdeError> {
        let mut outer_args: BTreeMap<String, BTypes> = BTreeMap::new();

        outer_args.insert("y".into(), BTypes::BSTRING(b"e".into()));
        outer_args.insert("t".into(), BTypes::BSTRING(tid.into()));

        let code = BTypes::INT(e.error_code().into());
        let message = BTypes::BSTRING(e.error_message().into());

        let combined_message = vec![code, message];
        outer_args.insert("e".into(), BTypes::LIST(combined_message));
        Ok(BTypes::DICT(outer_args))
    }
    pub fn get_tt(message: Vec<u8>) -> Result<(MicroVec<2>, BTreeMap<String, BTypes>), SerdeError> {
        // return actual typed tt?
        let deserialized =
            if let BTypes::DICT(d) = bencode::bencode::decode(&mut message.into_iter())? {
                d
            } else {
                // TODO: more helpful error message
                return Err(error::SerdeError::BencodeGenericError);
            };
        let transaction_id: MicroVec<2> = deserialized
            .get("t")
            .ok_or(SerdeError::MissingKey(Keys::TransactionId))?
            .try_into()?;
        Ok((transaction_id, deserialized))
    }
    pub fn convert(
        deserialized: BTreeMap<String, BTypes>,
        hint: Option<MessageTag>,
    ) -> Result<Self, SerdeError> {
        let transaction_id: Vec<u8> = deserialized
            .get("t")
            .ok_or(SerdeError::MissingKey(Keys::TransactionId))?
            .try_into()?;
        let y: String = deserialized
            .get("y")
            .ok_or(SerdeError::MissingKey(Keys::MessageType))?
            .try_into()?;
        // The key 'y' can have one of three values:
        //     a. 'e': Error
        //     b. 'r': Response Packet
        //     c. 'q': Query Packet -> 'q' is named, 'a' contains the actual arguments
        let message = match y.as_str() {
            "e" => Self::de_error(
                deserialized
                    .get("e")
                    .ok_or(SerdeError::MissingKey(Keys::Error))?,
            ),
            "r" => Self::de_response(
                deserialized
                    .get("r")
                    .ok_or(SerdeError::MissingKey(Keys::Response))?,
                hint.ok_or(SerdeError::NoHintProvided)?,
            ),
            "q" => Self::de_query(
                deserialized
                    .get("a")
                    .ok_or(SerdeError::MissingKey(Keys::QueryArguments))?,
                deserialized
                    .get("q")
                    .ok_or(SerdeError::MissingKey(Keys::Query))?
                    .try_into()?,
            ),
            _ => {
                return Err(SerdeError::InvalidMessageType);
            }
        };
        let message = message?;
        Ok(Self {
            transact_id: transaction_id[0..2].try_into().unwrap(), // remove unwrap
            message_type: message,
        })
    }

    fn de_error(error: &BTypes) -> Result<MessageType, SerdeError> {
        let dht_error;
        if let &BTypes::LIST(l) = &error {
            if let BTypes::INT(bint) = l[0] {
                match bint {
                    201 => dht_error = KrpcError::GenericError,
                    202 => dht_error = KrpcError::ServerError,
                    203 => dht_error = KrpcError::ProtocError,
                    _ => dht_error = KrpcError::UnknownMethod,
                }
                return Ok(MessageType::Error(dht_error));
            };
        };
        Err(error::SerdeError::UnknownDHTError)
    }

    fn de_response(response: &BTypes, hint: MessageTag) -> Result<MessageType, SerdeError> {
        // Variant 2
        let d = if let BTypes::DICT(d) = response {
            d
        } else {
            return Err(error::SerdeError::UnknownDHTError);
        };

        let id = if let BTypes::BSTRING(bs) = d.get("id").ok_or(SerdeError::MissingKey(Keys::Id))? {
            bs.clone().try_into()?
        } else {
            return Err(error::SerdeError::NoValidIDPresent);
        };

        match hint {
            MessageTag::Ping | MessageTag::AnnouncePeer => {
                let response = if hint == MessageTag::Ping {
                    ResponseType::Ping
                } else {
                    ResponseType::AnnouncePeer
                };
                Ok(MessageType::Response { id, response })
            }
            MessageTag::FindNode | MessageTag::GetPeers => {
                let token: Option<MicroVec<8>> = if let Some(bt) = d.get("token") {
                    let t: MicroVec<8> = bt.try_into()?;
                    Some(t)
                } else {
                    None
                };
                // get_peers responses may carry both "values" and "nodes"; prefer the peers
                let mut peer_response = Peers {
                    values: None,
                    nodes: None,
                };
                if let Some(BTypes::BSTRING(bs)) = d.get("nodes") {
                    if bs.len() % 26 != 0 {
                        return Err(SerdeError::BencodeGenericError);
                    }
                    let ips = bs
                        .chunks(26)
                        .map(|x| {
                            // unwraps below is okay, because we already checked bs.len() % 26 == 0
                            let node_id: [u8; 20] = x[0..20].try_into().unwrap();
                            let ip: [u8; 4] = x[20..24].try_into().unwrap();
                            let port = u16::from_be_bytes(x[24..26].try_into().unwrap());
                            NodeInfo {
                                id: node_id,
                                url: Url::from_ip_bytes(&ip, port, Scheme::UDP),
                            }
                        })
                        .collect();
                    if hint == MessageTag::FindNode {
                        return Ok(MessageType::Response {
                            id,
                            response: ResponseType::FindNode { nodes: ips },
                        });
                    }
                    peer_response.nodes = Some(ips);
                }
                if let Some(BTypes::LIST(l)) = d.get("values") {
                    // create urls from the compact url info contained in bs
                    // this contains the actual peers for the find_peers query
                    let ips = l
                        .iter()
                        .filter_map(|b| match b {
                            BTypes::BSTRING(bs) if bs.len() >= 6 => {
                                let ip: [u8; 4] = bs[0..4].try_into().ok()?;
                                let port = u16::from_be_bytes(bs[4..6].try_into().ok()?);
                                Some(Url::from_ip_bytes(&ip, port, Scheme::UDP))
                            }
                            _ => None,
                        })
                        .collect();
                    peer_response.values = Some(ips);
                }
                Ok(MessageType::Response {
                    id,
                    response: ResponseType::GetPeers {
                        token,
                        vals: peer_response,
                    },
                })
            }
        }
    }
    fn de_query(query: &BTypes, query_string: String) -> Result<MessageType, SerdeError> {
        let a;
        if let BTypes::DICT(key_a) = query {
            a = key_a;
        } else {
            return Err(error::SerdeError::InvalidMessageType);
        }

        let id: Vec<u8> = a
            .get("id")
            .ok_or(SerdeError::MissingKey(Keys::Id))?
            .try_into()?;
        let id = id.try_into()?;

        match query_string.as_str() {
            "ping" => Ok(MessageType::Query {
                id,
                query: QueryType::Ping,
            }),
            "find_node" => {
                let target = a
                    .get("target")
                    .ok_or(SerdeError::MissingKey(Keys::Target))?
                    .try_into()?;
                Ok(MessageType::Query {
                    id,
                    query: QueryType::FindNode { target },
                })
            }
            "get_peers" => {
                let info_hash = a
                    .get("info_hash")
                    .ok_or(SerdeError::MissingKey(Keys::InfoHash))?
                    .try_into()?;
                Ok(MessageType::Query {
                    id,
                    query: QueryType::GetPeers { info_hash },
                })
            }
            "announce_peer" => {
                let implied_port: usize = a
                    .get("implied_port")
                    .ok_or(SerdeError::MissingKey(Keys::ImpliedPort))?
                    .try_into()?;
                let implied_port = implied_port != 0;

                let info_hash = a
                    .get("info_hash")
                    .ok_or(SerdeError::MissingKey(Keys::InfoHash))?
                    .try_into()?;

                let port: usize = a
                    .get("port")
                    .ok_or(SerdeError::MissingKey(Keys::Port))?
                    .try_into()?;
                let port = port as u16;

                let token = a
                    .get("token")
                    .ok_or(SerdeError::MissingKey(Keys::Token))?
                    .try_into()?;

                Ok(MessageType::Query {
                    id,
                    query: QueryType::AnnouncePeer {
                        implied_port,
                        info_hash,
                        port,
                        token,
                    },
                })
            }
            // TODO: change error type
            _ => Err(error::SerdeError::InvalidMessageType),
        }
    }
}

//
#[cfg(test)]
mod test {

    use microvec::{microvec, MicroVec};
    use uttd::url::Url;

    use crate::{
        error::{Keys, SerdeError},
        serde::{
            MessageTag::{self, Ping},
            NodeInfo, Peers, QueryType, ResponseType,
        },
    };

    use super::{Krpc, MessageType};

    #[test]
    fn deserialize_response_transaction_id() -> Result<(), SerdeError> {
        let bytes = "d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re"
            .as_bytes()
            .to_vec();
        let (_, res) = Krpc::get_tt(bytes)?;
        let res = Krpc::convert(res, Some(MessageTag::Ping))?;
        Ok(assert_eq!(res.transact_id, ['a' as u8, 'a' as u8]))
    }
    #[test]
    fn deserialize_response_transaction_id_failed() -> Result<(), SerdeError> {
        let bytes = "d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re"
            .as_bytes()
            .to_vec();
        let (_, res) = Krpc::get_tt(bytes)?;
        let res = Krpc::convert(res, Some(MessageTag::Ping))?;
        Ok(assert_ne!(res.transact_id, ['b' as u8, 'b' as u8]))
    }
    #[test]
    fn deserialize_response_id() -> Result<(), SerdeError> {
        let bytes = "d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re"
            .as_bytes()
            .to_vec();

        let (_, res) = Krpc::get_tt(bytes)?;
        let res = Krpc::convert(res, Some(MessageTag::Ping))?;

        let expected_res = Krpc {
            transact_id: microvec!['a' as u8, 'a' as u8],
            message_type: MessageType::Response {
                id: b"mnopqrstuvwxyz123456".to_vec().try_into()?,
                response: ResponseType::Ping,
            },
        };

        Ok(assert_eq!(res, expected_res))
    }
    #[test]
    fn deserialize_peers() -> Result<(), SerdeError> {
        let bytes =
            b"d1:rd2:id20:abcdefghij01234567895:token8:deadbeef6:valuesl6:\x7f\x00\x00\x01\x1a\xe1ee1:t2:aa1:y1:re"
                .to_vec();
        let (_, res) = Krpc::get_tt(bytes)?;
        let res = Krpc::convert(res, Some(MessageTag::GetPeers))?;

        let token = Some(MicroVec::from(b"deadbeef"));
        let urls = vec![Url::new("udp://127.0.0.1:6881")?];

        let peer_response = Peers {
            values: Some(urls),
            nodes: None,
        };

        let expected_response = ResponseType::GetPeers {
            token,
            vals: peer_response,
        };

        Ok(assert_eq!(
            res,
            Krpc {
                transact_id: microvec![b'a', b'a'],
                message_type: MessageType::Response {
                    id: b"abcdefghij0123456789".to_owned().try_into().unwrap(),
                    response: expected_response
                }
            }
        ))
    }
    #[test]
    fn deserialize_nodes() -> Result<(), SerdeError> {
        let bytes =
            b"d1:rd2:id20:abcdefghij01234567895:nodes26:00000000000000000001\x7f\x00\x00\x01\x1a\xe1e1:t2:aa1:y1:re"
                .to_vec();
        let (_, res) = Krpc::get_tt(bytes)?;
        let res = Krpc::convert(res, Some(MessageTag::GetPeers))?;

        let url = Url::new("udp://127.0.0.1:6881")?;

        let peer_response = Peers {
            nodes: Some(vec![NodeInfo {
                id: b"00000000000000000001".to_owned().into(),
                url,
            }]),
            values: None,
        };

        let expected_response = ResponseType::GetPeers {
            token: None,
            vals: peer_response,
        };
        Ok(assert_eq!(
            res,
            Krpc {
                transact_id: microvec![b'a', b'a'],
                message_type: MessageType::Response {
                    id: b"abcdefghij0123456789".to_owned().try_into().unwrap(),
                    response: expected_response
                }
            }
        ))
    }

    #[test]
    fn test_serialize() -> Result<(), SerdeError> {
        let message = MessageType::Query {
            id: [0; 20],
            query: crate::serde::QueryType::Ping,
        };
        let krpc = Krpc::new(microvec!['a' as u8, 'a' as u8], message);
        let serialized_krpc = krpc.clone().serialize()?;
        let (_, res) = Krpc::get_tt(serialized_krpc)?;
        let res = Krpc::convert(res, None)?;
        Ok(assert_eq!(krpc, res))
    }

    #[test]
    fn test_serialized_response() -> Result<(), SerdeError> {
        let message = MessageType::Response {
            id: [0; 20],
            response: crate::serde::ResponseType::Ping,
        };
        let krpc = Krpc::new(microvec!['a' as u8, 'a' as u8], message);
        let serialized_krpc = krpc.clone().serialize()?;
        let (_, res) = Krpc::get_tt(serialized_krpc)?;
        let deserialized_krpc = Krpc::convert(res, Some(Ping))?;
        Ok(assert_eq!(krpc, deserialized_krpc))
    }

    #[test]
    fn serializae_announce() -> Result<(), SerdeError> {
        let ap = QueryType::AnnouncePeer {
            implied_port: true,
            info_hash: [0; 20],
            port: 6881,
            token: MicroVec::from(b"aoeusnthaoeusnthaaaa"),
        };

        let message = MessageType::Query {
            id: [0; 20],
            query: ap,
        };
        let krpc = Krpc::new(microvec!['a' as u8, 'a' as u8], message);

        let serialized_krpc = krpc.clone().serialize()?;

        let (_, res) = Krpc::get_tt(serialized_krpc)?;
        let deserialized_krpc = Krpc::convert(res, None)?;
        Ok(assert_eq!(krpc, deserialized_krpc))
    }
    #[test]
    fn error() {
        let bytes = "d1:rd2:id20:mnopqrstuvwxyz123456e1:y1:re"
            .as_bytes()
            .to_vec();
        let res = Krpc::get_tt(bytes);
        assert_eq!(res, Err(SerdeError::MissingKey(Keys::TransactionId)))
    }
    // failing, says pass but the error isn't expected
    #[test]
    fn slice_error() {
        let bytes = "d1:rd2:id99:mnope1:t2:aa1:y1:re".as_bytes().to_vec();
        let res = Krpc::get_tt(bytes);
        assert_eq!(res, Err(SerdeError::MissingKey(Keys::TransactionId)))
    }
}
