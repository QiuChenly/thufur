//! Host USB devices on hosts without a passthrough of their own: none open.
use crate::device::usb::{
    Setup, Speed,
    passthrough::{Done, Gone, Host},
};
use std::sync::Arc;

pub enum Accessory {}

impl Accessory {
    pub fn open(_representation: &[u8]) -> Result<Arc<Self>, String> {
        Err("this host cannot give its USB devices to a machine".into())
    }
}

impl Host for Accessory {
    fn speed(&self) -> Speed {
        match *self {}
    }

    fn control(&self, _setup: Setup, _data: Vec<u8>, _done: Done) {
        match *self {}
    }

    fn transfer(&self, _address: u8, _data: Vec<u8>, _done: Done) {
        match *self {}
    }

    fn configure(&self, _value: u8, _done: Done) {
        match *self {}
    }

    fn select(&self, _interface: u8, _alternate: u8, _done: Done) {
        match *self {}
    }

    fn clear_halt(&self, _address: u8, _done: Done) {
        match *self {}
    }

    fn abort(&self, _address: u8) {
        match *self {}
    }

    fn watch(&self, _gone: Gone) {
        match *self {}
    }
}
