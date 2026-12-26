//! A fake LPD (RFC 1179) listener that checks the command sequence.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct LpdJob {
    pub queue: String,
    pub control_name: String,
    pub control: String,
    pub data_name: String,
    pub data: Vec<u8>,
    pub peer_port: u16,
}

#[derive(Default)]
pub struct State {
    pub jobs: Vec<LpdJob>,
    /// Refuse the queue with a nonzero ack.
    pub refuse: bool,
    /// Never ack (stall).
    pub stall: bool,
    /// Close the connection at once, without a word (a printer that insists
    /// on a reserved source port does this).
    pub close_at_start: bool,
    /// Take the whole data file, then close without the last ack (a lost ack).
    pub close_before_final_ack: bool,
    /// Connections seen, and data files taken completely.
    pub connections: usize,
    pub data_files: usize,
    pub errors: Vec<String>,
}

pub struct FakeLpd {
    pub port: u16,
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl FakeLpd {
    pub fn start() -> FakeLpd {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let st = st.clone();
                        std::thread::spawn(move || {
                            let _ = s.set_nonblocking(false);
                            if let Err(e) = handle(s, &st) {
                                st.lock().unwrap().errors.push(e.to_string());
                            }
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        FakeLpd { port, state, stop }
    }

    pub fn uri(&self, queue: &str) -> String {
        format!("lpd://127.0.0.1:{}/{queue}", self.port)
    }

    pub fn wait_jobs(&self, n: usize) -> Vec<LpdJob> {
        for _ in 0..500 {
            let j = self.state.lock().unwrap().jobs.clone();
            if j.len() >= n {
                return j;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.state.lock().unwrap().jobs.clone()
    }
}

impl Drop for FakeLpd {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn read_line(s: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        if s.read(&mut b)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof in command"));
        }
        if b[0] == b'\n' {
            return Ok(line);
        }
        line.push(b[0]);
        if line.len() > 1024 {
            return Err(std::io::Error::other("command too long"));
        }
    }
}

fn handle(mut s: TcpStream, st: &Arc<Mutex<State>>) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let peer = s.peer_addr().map(|a| a.port()).unwrap_or(0);
    {
        let mut g = st.lock().unwrap();
        g.connections += 1;
        if g.close_at_start {
            return Ok(());
        }
    }
    if st.lock().unwrap().stall {
        std::thread::sleep(Duration::from_secs(120));
        return Ok(());
    }
    let cmd = read_line(&mut s)?;
    if cmd.first() != Some(&2) {
        return Err(std::io::Error::other("expected receive-a-printer-job (02)"));
    }
    let queue = String::from_utf8_lossy(&cmd[1..]).trim().to_string();
    if st.lock().unwrap().refuse {
        s.write_all(&[1])?;
        return Ok(());
    }
    s.write_all(&[0])?;
    let mut job = LpdJob { queue, peer_port: peer, ..Default::default() };
    // subcommands until the connection ends
    while let Ok(line) = read_line(&mut s) {
        let kind = line.first().copied().unwrap_or(0);
        let rest = String::from_utf8_lossy(&line[1..]).to_string();
        let (count, name) = rest.split_once(' ').unwrap_or(("0", ""));
        let count: usize = count.parse().map_err(|_| std::io::Error::other("bad count"))?;
        if count > 64 << 20 {
            return Err(std::io::Error::other("too big"));
        }
        s.write_all(&[0])?;
        let mut data = vec![0u8; count];
        s.read_exact(&mut data)?;
        let mut term = [0u8; 1];
        s.read_exact(&mut term)?;
        if term[0] != 0 {
            return Err(std::io::Error::other("missing terminator"));
        }
        if kind == 3 {
            let mut g = st.lock().unwrap();
            g.data_files += 1;
            if g.close_before_final_ack {
                return Ok(());
            }
        }
        s.write_all(&[0])?;
        match kind {
            2 => {
                job.control = String::from_utf8_lossy(&data).to_string();
                job.control_name = name.to_string();
            }
            3 => {
                job.data = data;
                job.data_name = name.to_string();
            }
            _ => return Err(std::io::Error::other("unknown subcommand")),
        }
    }
    st.lock().unwrap().jobs.push(job);
    Ok(())
}
