//! Keeps the app to one window. Whoever holds the lock file is the running app;
//! a later start knocks on its door and leaves once it is answered.

use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

/// How long a later start waits. An app that is just closing never answers,
/// but gives up the lock well within this time.
const PATIENCE: Duration = Duration::from_secs(5);
const LONGEST_PATH: u64 = 64 * 1024;

pub enum Claim {
    /// This is the only one running.
    First(Door),
    /// The running app has taken over.
    Answered,
}

/// Must be kept for as long as the app runs.
pub struct Door {
    _lock: Option<File>,
    listener: Option<TcpListener>,
}

/// The app was started again, perhaps with a file to open.
pub struct Knock {
    pub file: Option<PathBuf>,
    visitor: TcpStream,
}

/// Finds out whether the app is already running. If so, passes `file` on.
pub fn claim(folder: &Path, file: Option<&Path>) -> Result<Claim, String> {
    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        match lock(folder) {
            Ok(lock) => return Ok(Claim::First(Door::open(folder, lock))),
            Err(TryLockError::WouldBlock) => {
                let left = PATIENCE.saturating_sub(started.elapsed());
                if knock(folder, file, left).is_some() {
                    return Ok(Claim::Answered);
                }
                thread::sleep(Duration::from_millis(50));
            }
            // Better two windows than none.
            Err(TryLockError::Error(_)) => {
                return Ok(Claim::First(Door {
                    _lock: None,
                    listener: None,
                }));
            }
        }
    }
    Err("Awesome Capture is already open.".into())
}

fn lock(folder: &Path) -> Result<File, TryLockError> {
    let open = || {
        fs::create_dir_all(folder)?;
        File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(folder.join("running.lock"))
    };
    let file = open().map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

fn port_file(folder: &Path) -> PathBuf {
    folder.join("running.port")
}

/// Nothing if the running app did not answer.
fn knock(folder: &Path, file: Option<&Path>, patience: Duration) -> Option<()> {
    let port: u16 = fs::read_to_string(port_file(folder)).ok()?.parse().ok()?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500)).ok()?;
    if let Some(file) = file {
        let file = std::path::absolute(file).ok()?;
        stream.write_all(file.to_str()?.as_bytes()).ok()?;
    }
    stream.shutdown(std::net::Shutdown::Write).ok()?;
    stream
        .set_read_timeout(Some(patience.max(Duration::from_millis(50))))
        .ok()?;
    stream.read_exact(&mut [0]).ok()
}

impl Door {
    fn open(folder: &Path, lock: File) -> Self {
        // Only this computer can reach the address.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| {
                let port = listener.local_addr()?.port();
                fs::write(port_file(folder), port.to_string())?;
                Ok(listener)
            })
            .ok();
        Self {
            _lock: Some(lock),
            listener,
        }
    }

    /// Passes on every knock from now on. `wake` is called after each.
    pub fn listen(&mut self, wake: impl Fn() + Send + 'static) -> Receiver<Knock> {
        let (send, knocks) = channel();
        if let Some(listener) = self.listener.take() {
            thread::spawn(move || {
                for mut visitor in listener.incoming().flatten() {
                    let _ = visitor.set_read_timeout(Some(Duration::from_secs(1)));
                    let mut path = String::new();
                    if (&mut visitor)
                        .take(LONGEST_PATH)
                        .read_to_string(&mut path)
                        .is_err()
                    {
                        continue;
                    }
                    let file = (!path.is_empty()).then(|| path.into());
                    if send.send(Knock { file, visitor }).is_err() {
                        break;
                    }
                    wake();
                }
            });
        }
        knocks
    }
}

impl Knock {
    /// Tells the later start that it can leave.
    pub fn answer(mut self) {
        let _ = self.visitor.write_all(&[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("awesome-door-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn first(folder: &Path) -> Door {
        match claim(folder, None).unwrap() {
            Claim::First(door) => door,
            Claim::Answered => panic!("nobody else is running"),
        }
    }

    #[test]
    fn a_second_start_hands_its_file_over() {
        let folder = folder("second");
        let mut door = first(&folder);
        let knocks = door.listen(|| {});
        let answering = thread::spawn(move || {
            [(); 2].map(|()| {
                let knock = knocks.recv().unwrap();
                let file = knock.file.clone();
                knock.answer();
                file
            })
        });
        let file = folder.join("ภาพ one.png");
        for file in [None, Some(file.as_path())] {
            assert!(matches!(claim(&folder, file), Ok(Claim::Answered)));
        }
        assert_eq!(answering.join().unwrap(), [None, Some(file)]);
        drop(door);
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn starting_while_the_other_one_closes_opens_a_window() {
        let folder = folder("closing");
        let mut door = first(&folder);
        let knocks = door.listen(|| {});
        let closing = thread::spawn(move || {
            // Hears the knock, but closes without an answer.
            drop(knocks.recv());
            drop(knocks);
            drop(door);
        });
        drop(first(&folder));
        closing.join().unwrap();
        let _ = fs::remove_dir_all(folder);
    }
}
