//! The network session and playback controller, the same protocol as the
//! Android app:
//!   TCP get_format -> [cmd][size][protobuf AudioFormat]
//!       start_play -> [cmd][id]
//!       heartbeat  <- every 3 s, answer with the same command
//!   UDP [id] once, then raw PCM datagrams.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::audio::{self, Player};

const CMD_GET_FORMAT: u32 = 1;
const CMD_START_PLAY: u32 = 2;
const CMD_HEARTBEAT: u32 = 3;

#[derive(Clone, Default)]
pub struct Status {
    pub state: String,
    pub detail: String,
}

pub struct Shared {
    status: Mutex<Status>,
    active: AtomicBool,
    gain_db: AtomicU32,
    muted: AtomicBool,
    auto_reconnect: AtomicBool,
    retry_delay: AtomicU32,
}

impl Shared {
    fn new() -> Self {
        Self {
            status: Mutex::new(Status {
                state: "Stopped".into(),
                detail: String::new(),
            }),
            active: AtomicBool::new(false),
            gain_db: AtomicU32::new(0.0f32.to_bits()),
            muted: AtomicBool::new(false),
            auto_reconnect: AtomicBool::new(true),
            retry_delay: AtomicU32::new(2),
        }
    }

    fn set_status(&self, state: impl Into<String>, detail: impl Into<String>) {
        let mut status = self.status.lock().unwrap();
        status.state = state.into();
        status.detail = detail.into();
    }
}

pub struct Controller {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Controller {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::new()),
            stop: Arc::new(AtomicBool::new(false)),
            join: None,
        }
    }

    pub fn start(&mut self, host: String, port: u16, device: String, latency_ms: u32) {
        self.stop();
        self.stop.store(false, Ordering::Relaxed);

        let shared = self.shared.clone();
        let stop = self.stop.clone();
        self.join = Some(thread::spawn(move || {
            worker(host, port, device, latency_ms, shared, stop);
        }));
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    pub fn snapshot(&self) -> (Status, bool) {
        let status = self.shared.status.lock().unwrap().clone();
        (status, self.shared.active.load(Ordering::Relaxed))
    }

    pub fn set_gain_linear(&self, linear: f32) {
        let db = if linear <= 0.0001 {
            -60.0
        } else {
            20.0 * linear.log10()
        };
        self.shared.gain_db.store(db.to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_auto_reconnect(&self, enabled: bool) {
        self.shared.auto_reconnect.store(enabled, Ordering::Relaxed);
    }

    pub fn set_retry_delay(&self, seconds: u32) {
        self.shared.retry_delay.store(seconds.max(1), Ordering::Relaxed);
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker(
    host: String,
    port: u16,
    device: String,
    latency_ms: u32,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
) {
    shared.active.store(true, Ordering::Relaxed);

    while !stop.load(Ordering::Relaxed) {
        shared.set_status("Connecting", format!("{host}:{port}"));
        let result = session(&host, port, &device, latency_ms, &shared, &stop);

        if stop.load(Ordering::Relaxed) {
            break;
        }

        if let Err(error) = result {
            shared.set_status("Disconnected", error);
        }

        if !shared.auto_reconnect.load(Ordering::Relaxed) {
            break;
        }

        let delay = shared.retry_delay.load(Ordering::Relaxed).max(1);
        shared.set_status("Retrying", format!("in {delay} s ..."));
        for _ in 0..delay * 10 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    shared.active.store(false, Ordering::Relaxed);
    shared.set_status("Stopped", "");
}

fn read_u32(stream: &mut TcpStream) -> std::io::Result<u32> {
    let mut buffer = [0u8; 4];
    stream.read_exact(&mut buffer)?;
    Ok(u32::from_le_bytes(buffer))
}

fn write_u32(stream: &mut TcpStream, value: u32) -> std::io::Result<()> {
    stream.write_all(&value.to_le_bytes())
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|error| format!("cannot resolve {host}: {error}"))?;
    let all: Vec<SocketAddr> = addresses.collect();
    all.iter()
        .find(|address| address.is_ipv4())
        .or_else(|| all.first())
        .copied()
        .ok_or_else(|| format!("cannot resolve {host}"))
}

fn session(
    host: &str,
    port: u16,
    device: &str,
    latency_ms: u32,
    shared: &Shared,
    stop: &AtomicBool,
) -> Result<(), String> {
    let server = resolve(host, port)?;

    let mut stream = TcpStream::connect_timeout(&server, Duration::from_secs(3))
        .map_err(|error| format!("connect: {error}"))?;
    let _ = stream.set_nodelay(true);
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|error| error.to_string())?;

    write_u32(&mut stream, CMD_GET_FORMAT).map_err(|error| error.to_string())?;
    if read_u32(&mut stream).map_err(|error| error.to_string())? != CMD_GET_FORMAT {
        return Err("unexpected reply to get_format".into());
    }
    let size = read_u32(&mut stream).map_err(|error| error.to_string())? as usize;
    if size == 0 || size > 1024 * 1024 {
        return Err("invalid audio format size".into());
    }
    let mut payload = vec![0u8; size];
    stream
        .read_exact(&mut payload)
        .map_err(|error| error.to_string())?;
    let format = audio::parse_format(&payload).ok_or("cannot parse the audio format")?;

    let mut player = Player::open(format, device, latency_ms)?;

    write_u32(&mut stream, CMD_START_PLAY).map_err(|error| error.to_string())?;
    if read_u32(&mut stream).map_err(|error| error.to_string())? != CMD_START_PLAY {
        return Err("unexpected reply to start_play".into());
    }
    let id = read_u32(&mut stream).map_err(|error| error.to_string())? as i32;
    if id <= 0 {
        return Err("the server returned an invalid session id".into());
    }

    let local_ip = stream.local_addr().map_err(|error| error.to_string())?.ip();
    let udp = UdpSocket::bind((local_ip, 0)).map_err(|error| format!("udp bind: {error}"))?;
    udp.send_to(&id.to_le_bytes(), server)
        .map_err(|error| format!("udp send: {error}"))?;
    udp.set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(50)))
        .map_err(|error| error.to_string())?;

    shared.set_status("Playing", format.describe());

    let mut buffer = vec![0u8; 65536];
    let mut last_heartbeat = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let mut fds = [
            libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: udp.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, 200) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll: {error}"));
        }

        if fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match read_u32(&mut stream) {
                Ok(CMD_HEARTBEAT) => {
                    last_heartbeat = Instant::now();
                    write_u32(&mut stream, CMD_HEARTBEAT).map_err(|error| error.to_string())?;
                }
                Ok(_) => {}
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::TimedOut => {}
                Err(error) => return Err(error.to_string()),
            }
        }

        if fds[1].revents & libc::POLLIN != 0 {
            match udp.recv(&mut buffer) {
                Ok(count) => {
                    let gain_db = f32::from_bits(shared.gain_db.load(Ordering::Relaxed));
                    let gain = if shared.muted.load(Ordering::Relaxed) {
                        0.0
                    } else {
                        10f32.powf(gain_db / 20.0)
                    };
                    player.write(&buffer[..count], gain)?;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(format!("udp receive: {error}")),
            }
        }

        if last_heartbeat.elapsed() > Duration::from_secs(5) {
            return Err("heartbeat timeout".into());
        }
    }

    Ok(())
}
