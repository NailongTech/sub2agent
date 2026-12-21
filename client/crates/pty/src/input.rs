//! Reads what is typed, without taking a key more than the session needs: the
//! next reader of the terminal gets the next key.

use std::io;

use tokio::sync::mpsc;

const CHUNK: usize = 8192;

/// Typed bytes, read by a thread. Dropping it stops the reading (on Windows
/// only after one more key, as a console read cannot be interrupted there).
pub struct Input {
    chunks: mpsc::Receiver<Vec<u8>>,
    #[cfg(unix)]
    reader: unix::Reader,
}

impl Input {
    /// `None` once the input has ended. Cancel safe.
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        self.chunks.recv().await
    }
}

#[cfg(unix)]
impl Input {
    pub fn stdin() -> io::Result<Self> {
        Self::read(io::stdin())
    }

    pub fn read(from: impl std::os::fd::AsFd + Send + 'static) -> io::Result<Self> {
        let (sender, chunks) = mpsc::channel(1);
        let reader = unix::Reader::start(from, sender)?;
        Ok(Self { chunks, reader })
    }
}

#[cfg(unix)]
impl Drop for Input {
    fn drop(&mut self) {
        // The thread may be waiting to hand over a chunk.
        self.chunks.close();
        self.reader.stop();
    }
}

#[cfg(unix)]
mod unix {
    use std::io;
    use std::os::fd::{AsFd, OwnedFd};
    use std::thread::JoinHandle;

    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::io::Errno;
    use tokio::sync::mpsc::Sender;

    use super::CHUNK;

    pub struct Reader {
        thread: Option<JoinHandle<()>>,
        /// Closing it wakes the thread.
        stop: Option<OwnedFd>,
    }

    impl Reader {
        pub fn start(
            from: impl AsFd + Send + 'static,
            chunks: Sender<Vec<u8>>,
        ) -> io::Result<Self> {
            // macOS has no pipe2, so close-on-exec is set after.
            let (stopped, stop) = rustix::pipe::pipe()?;
            for end in [&stopped, &stop] {
                rustix::io::fcntl_setfd(end, rustix::io::FdFlags::CLOEXEC)?;
            }
            let thread = std::thread::Builder::new()
                .name("input".into())
                .spawn(move || read(from, &stopped, &chunks))?;
            Ok(Self {
                thread: Some(thread),
                stop: Some(stop),
            })
        }

        pub fn stop(&mut self) {
            drop(self.stop.take());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn read(from: impl AsFd, stopped: &OwnedFd, chunks: &Sender<Vec<u8>>) {
        let mut buffer = [0; CHUNK];
        loop {
            let mut fds = [
                PollFd::new(&from, PollFlags::IN),
                PollFd::new(stopped, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(Errno::INTR) => continue,
                Err(_) => return,
                Ok(_) if !fds[1].revents().is_empty() => return,
                Ok(_) => {}
            }
            match rustix::io::read(&from, &mut buffer) {
                Err(Errno::INTR | Errno::AGAIN) => {}
                Ok(0) | Err(_) => return,
                Ok(count) => {
                    if chunks.blocking_send(buffer[..count].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
impl Input {
    pub fn stdin() -> io::Result<Self> {
        use std::io::{IsTerminal, Read};

        let (sender, chunks) = mpsc::channel(1);
        std::thread::Builder::new()
            .name("input".into())
            .spawn(move || {
                let mut stdin = io::stdin();
                let console = stdin.is_terminal();
                let mut buffer = [0; CHUNK];
                loop {
                    let chunk = match stdin.read(&mut buffer) {
                        // The standard library takes Ctrl+Z for the end.
                        Ok(0) if console => vec![0x1a],
                        Ok(0) | Err(_) => return,
                        Ok(count) => buffer[..count].to_vec(),
                    };
                    if sender.blocking_send(chunk).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self { chunks })
    }
}
