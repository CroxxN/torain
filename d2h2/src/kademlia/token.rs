use std::time::{SystemTime, UNIX_EPOCH};

use crypto::{sha1::Sha1, tinymt::TinyMT};
use microvec::MicroVec;
use uttd::url::Url;

// TODO: remove the allow once `act` hands out real tokens instead of `microvec![0]`
#[allow(dead_code)]
pub struct Token {
    // secret for now
    curr_secret: u32,
    // secret 5 minutes ago, valid for 10 minutes
    prev_secret: u32,
    last_updated: SystemTime,
}

impl Token {
    pub fn get(url: &Url) -> MicroVec<8> {
        let url = url.host.as_bytes();
        let mut sha = Sha1::new();
        let rnd = TinyMT::rand(
            SystemTime::now()
                .to_owned()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_micros() as u32,
        )
        .get_u32();
        sha.append_hash(url);
        sha.append_hash(rnd.to_ne_bytes().as_slice());
        let hash = sha.get_hash();
        MicroVec::from(&hash[0..8])
    }
    pub fn check(url: &Url) -> bool {
        true
    }
}
