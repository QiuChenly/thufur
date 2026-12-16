//! A machine's serial port as the host sees it: where the guest's bytes go
//! and where the host's come from. One port serves every machine of a
//! session, so what is typed into it reaches the machine that runs now.
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex, Weak},
    thread,
};

pub trait Receiver: Send + Sync {
    /// Takes bytes from the host into the receive FIFO.
    fn receive(&self, bytes: &[u8]);
}

pub struct Port {
    output: Mutex<Box<dyn Write + Send>>,
    receiver: Mutex<Option<Weak<dyn Receiver>>>,
}

impl Port {
    /// A port that sends what the guest transmits to `output`.
    pub fn new(output: Box<dyn Write + Send>) -> Arc<Self> {
        Arc::new(Self {
            output: Mutex::new(output),
            receiver: Mutex::default(),
        })
    }

    /// Sends what the guest transmits to `output` from now on.
    pub fn connect(&self, output: Box<dyn Write + Send>) {
        *self.output.lock().unwrap() = output;
    }

    /// Gives what `input` yields to the machine's UART, on a thread of its
    /// own, until it ends.
    pub fn listen(self: &Arc<Self>, mut input: impl Read + Send + 'static) -> io::Result<()> {
        let port = Arc::clone(self);
        let read = move || {
            let mut bytes = [0; 256];
            while let Ok(count @ 1..) = input.read(&mut bytes) {
                let receiver = port.receiver.lock().unwrap().clone();
                if let Some(receiver) = receiver.and_then(|receiver| receiver.upgrade()) {
                    receiver.receive(&bytes[..count]);
                }
            }
        };
        thread::Builder::new().name("serial".into()).spawn(read)?;
        Ok(())
    }

    pub fn attach(&self, receiver: Weak<dyn Receiver>) {
        *self.receiver.lock().unwrap() = Some(receiver);
    }

    /// What a UART transmits into.
    pub fn writer(self: &Arc<Self>) -> Box<dyn Write + Send> {
        Box::new(Writer(Arc::clone(self)))
    }
}

struct Writer(Arc<Port>);

impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // Best effort: a guest's transmitter never fails.
        let mut output = self.0.output.lock().unwrap();
        let _ = output.write_all(data).and_then(|()| output.flush());
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
