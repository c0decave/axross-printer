//! A fake raw 9100 listener: captures what is sent, answers `@PJL INFO ...`
//! and `@PJL USTATUS` from a table, and can stall or reset.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// Accept, read nothing, never close (the socket buffers fill up).
    Stall,
    /// Accept and close at once.
    Reset,
    /// A printer without PJL: reads and says nothing.
    Silent,
}

#[derive(Default)]
pub struct State {
    pub jobs: Vec<Vec<u8>>,
    pub mode: Mode,
    /// `INFO ID` etc: (variable, answer line without the leading echo).
    pub pjl: Vec<(String, String)>,
    /// Connections that carried any `@PJL` text (queries or jobs).
    pub pjl_connections: usize,
    /// Connections seen at all (a bare connect included).
    pub connections: usize,
}

pub struct Fake9100 {
    pub port: u16,
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Fake9100 {
    pub fn start() -> Fake9100 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            pjl: vec![
                ("ID".into(), "\"Axross Test LaserJet 9000\"".into()),
                ("CONFIG".into(), "\r\nLANGUAGES=PCL PCLXL POSTSCRIPT\r\nMEMORY=64MB".into()),
                ("PAGECOUNT".into(), "1234".into()),
                ("STATUS".into(), "CODE=10001\r\nDISPLAY=\"Ready\"\r\nONLINE=TRUE".into()),
            ],
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let st = st.clone();
                        std::thread::spawn(move || {
                            let _ = s.set_nonblocking(false);
                            let _ = handle(s, st);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Fake9100 { port, state, stop }
    }

    pub fn uri(&self) -> String {
        format!("socket://127.0.0.1:{}", self.port)
    }

    pub fn set_mode(&self, m: Mode) {
        self.state.lock().unwrap().mode = m;
    }

    pub fn jobs(&self) -> Vec<Vec<u8>> {
        self.state.lock().unwrap().jobs.clone()
    }

    /// Wait until `n` jobs arrived (or 5 s).
    pub fn wait_jobs(&self, n: usize) -> Vec<Vec<u8>> {
        for _ in 0..500 {
            let j = self.jobs();
            if j.len() >= n {
                return j;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.jobs()
    }
}

impl Drop for Fake9100 {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn handle(mut s: TcpStream, st: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mode = {
        let mut g = st.lock().unwrap();
        g.connections += 1;
        g.mode.clone()
    };
    match mode {
        Mode::Reset => return Ok(()),
        Mode::Stall => {
            std::thread::sleep(Duration::from_secs(120));
            return Ok(());
        }
        _ => {}
    }
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let mut answered = 0usize;
    loop {
        let n = match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        data.extend_from_slice(&buf[..n]);
        if mode == Mode::Normal {
            // answer every complete `@PJL INFO x` / `@PJL INQUIRE x` line once
            let text = String::from_utf8_lossy(&data[answered..]).to_string();
            for line in text.split('\n') {
                let l = line.trim_end_matches('\r');
                if let Some(i) = l.find("@PJL INFO ") {
                    let key = l[i + 10..].trim().to_string();
                    let ans = st.lock().unwrap().pjl.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
                    if let Some(v) = ans {
                        s.write_all(format!("@PJL INFO {key}\r\n{v}\r\n\x0c").as_bytes())?;
                    }
                }
            }
            answered = data.len();
        }
        if data.len() > 64 << 20 {
            break;
        }
    }
    if String::from_utf8_lossy(&data).contains("@PJL") {
        st.lock().unwrap().pjl_connections += 1;
    }
    // probes (a bare connect) and status queries are not jobs
    let query = data.len() < 200 && String::from_utf8_lossy(&data).contains("@PJL INFO ");
    if !data.is_empty() && !query {
        st.lock().unwrap().jobs.push(data);
    }
    Ok(())
}
