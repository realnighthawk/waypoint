//! What Tower and Pilot share, written once.

pub mod contract;
pub mod link;
pub mod proxy;
pub mod seal;
pub mod shutdown;
pub mod upstream;

#[cfg(feature = "testing")]
pub mod testing;
pub mod tls;
