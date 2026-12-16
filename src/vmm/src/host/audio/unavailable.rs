//! Hosts without an audio service of their own yet: no output or input
//! opens, so the guest runs silent.
use super::Ring;
use crate::{Error, Result};
use std::sync::Arc;

pub enum Output {}

impl super::Output for Output {
    fn start(_rings: Vec<Arc<Ring>>) -> Result<Self> {
        Err(Error::Config("this host has no audio service yet".into()))
    }
}

pub enum Input {}

impl super::Input for Input {
    fn start(_ring: Arc<Ring>) -> Result<Self> {
        Err(Error::Config("this host has no audio service yet".into()))
    }
}
