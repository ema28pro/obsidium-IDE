//! Un caso al azar por cada semilla que llega por la entrada: la misma semilla da el mismo caso en cualquier version.
//! Lo lanza `montecarlo.mjs`. Solo usa lo publico de `workbench-server`, que es igual en todas las versiones que compara.

use serde_json::{Value as Json, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use workbench_server::channel::Channel;
use workbench_server::environment::uri_path;
use workbench_server::fs_channel::FsChannel;
use workbench_server::search::Search;
use workbench_server::server::{Options, Server};
use workbench_server::value::{Value, encode};

// ---------- Memoria pedida ----------

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    TOTAL.fetch_add(size, Relaxed);
    let now = NOW.fetch_add(size, Relaxed) + size;
    PEAK.fetch_max(now, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grow(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        grow(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if size > layout.size() {
            grow(size - layout.size());
        } else {
            NOW.fetch_sub(layout.size() - size, Relaxed);
        }
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn QueryProcessCycleTime(process: isize, cycles: *mut u64) -> i32;
}

/// Los de todos los hilos del proceso.
fn cycles() -> u64 {
    let mut cycles = 0;
    unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles) };
    cycles
}

struct Measure {
    start: Instant,
    cycles: u64,
    memory: usize,
    total: usize,
}

impl Measure {
    fn start() -> Self {
        // Que otros hilos acaben de soltar lo del caso anterior.
        let mut last = usize::MAX;
        for _ in 0..50 {
            let now = NOW.load(Relaxed);
            if now == last {
                break;
            }
            last = now;
            thread::sleep(Duration::from_millis(2));
        }
        let memory = NOW.load(Relaxed);
        PEAK.store(memory, Relaxed);
        Self { memory, total: TOTAL.load(Relaxed), cycles: cycles(), start: Instant::now() }
    }

    fn end(self) -> Json {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        json!({
            "ms": ms,
            "ciclos": cycles() - self.cycles,
            "pico": PEAK.load(Relaxed) - self.memory,
            "total": TOTAL.load(Relaxed) - self.total,
        })
    }
}

// ---------- Azar ----------

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Los dos extremos incluidos.
    fn range(&mut self, from: usize, to: usize) -> usize {
        from + (self.next() % (to - from + 1) as u64) as usize
    }
    /// Tan probable entre 1 y 10 como entre 10 y 100.
    fn spread(&mut self, from: f64, to: f64) -> usize {
        (from * (to / from).powf(self.unit())) as usize
    }
    fn word(&mut self, from: usize, to: usize) -> String {
        let word: String = (0..self.range(from, to)).map(|_| (b'a' + self.range(0, 25) as u8) as char).collect();
        // Windows los reserva.
        if matches!(word.as_str(), "aux" | "con" | "nul" | "prn") { word + "x" } else { word }
    }
}

fn uri(path: &Path) -> Value {
    Value::Json(json!({ "$mid": 1, "scheme": "file", "authority": "", "path": uri_path(path) }))
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

type Case = Box<dyn FnMut(&mut Random) -> Json>;

// ---------- Abrir archivos desde la ventana, por el socket ----------

struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    /// Lo que falta del frame de WebSocket que se esta leyendo.
    left: usize,
    sent: u32,
    received: u32,
    skipped: Vec<u8>,
}

impl Client {
    fn connect(port: u16) -> Self {
        let mut writer = TcpStream::connect(("127.0.0.1", port)).unwrap();
        writer.set_nodelay(true).unwrap();
        writer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(
            writer,
            "GET /?reconnectionToken=medir&reconnection=false&skipWebSocketFrames=false HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .unwrap();
        let mut reader = BufReader::with_capacity(64 * 1024, writer.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains(" 101 "), "{line}");
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        let mut client = Self { reader, writer, left: 0, sent: 0, received: 0, skipped: vec![0; 64 * 1024] };
        client.send(2, br#"{"type":"auth","auth":"token","data":"x"}"#);
        client.wait_for(2);
        client.send(2, br#"{"type":"connectionType","desiredConnectionType":1,"signedData":"obsidium"}"#);
        client.wait_for(2);
        client.send(1, &[0]);
        client.wait_for(1);
        client
    }

    fn send(&mut self, kind: u8, data: &[u8]) {
        let id = if kind == 1 {
            self.sent += 1;
            self.sent
        } else {
            0
        };
        let len = 13 + data.len();
        assert!(len < 65536);
        let mut frame = vec![0x82, 0x80 | 126];
        frame.extend((len as u16).to_be_bytes());
        frame.extend([0; 4]);
        frame.push(kind);
        frame.extend(id.to_be_bytes());
        frame.extend(self.received.to_be_bytes());
        frame.extend((data.len() as u32).to_be_bytes());
        frame.extend(data);
        self.writer.write_all(&frame).unwrap();
    }

    fn fill(&mut self, out: &mut [u8]) {
        let mut done = 0;
        while done < out.len() {
            if self.left == 0 {
                let mut head = [0; 2];
                self.reader.read_exact(&mut head).unwrap();
                assert!(matches!(head[0] & 0x0f, 0 | 2), "frame inesperado: {}", head[0]);
                self.left = match head[1] & 0x7f {
                    126 => {
                        let mut len = [0; 2];
                        self.reader.read_exact(&mut len).unwrap();
                        u16::from_be_bytes(len) as usize
                    }
                    127 => {
                        let mut len = [0; 8];
                        self.reader.read_exact(&mut len).unwrap();
                        u64::from_be_bytes(len) as usize
                    }
                    len => len as usize,
                };
                continue;
            }
            let end = out.len().min(done + self.left);
            self.reader.read_exact(&mut out[done..end]).unwrap();
            self.left -= end - done;
            done = end;
        }
    }

    /// Lee hasta un mensaje de ese tipo y devuelve lo que ocupa.
    fn wait_for(&mut self, kind: u8) -> usize {
        loop {
            let mut head = [0; 13];
            self.fill(&mut head);
            let number = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap());
            let (id, len) = (number(1), number(9) as usize);
            let mut buffer = std::mem::take(&mut self.skipped);
            let mut left = len;
            while left > 0 {
                let part = left.min(buffer.len());
                self.fill(&mut buffer[..part]);
                left -= part;
            }
            self.skipped = buffer;
            if head[0] == 1 {
                self.received = id;
                self.send(3, &[]);
            }
            if head[0] == kind {
                return len;
            }
        }
    }
}

fn open_files(dir: PathBuf) -> Case {
    let options = Options {
        workbench_dir: dir.clone(),
        exthost_entry: dir.join("bootstrap-exthost.js"),
        data_dir: dir.clone(),
        token: "token".into(),
        port: 0,
        enable_workspace_trust: true,
        channels: Box::new(|_| HashMap::from([("remoteFilesystem".to_owned(), Arc::new(FsChannel::new()) as Arc<dyn Channel>)])),
    };
    let server = Server::bind(options).unwrap();
    let port = server.url(None).split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
    thread::spawn(move || server.run());
    let mut client = Client::connect(port);
    let mut request = 0;
    Box::new(move |random| {
        // De 2 KB a 20 MB, y hasta cuatro a la vez.
        let sizes: Vec<usize> = (0..random.range(1, 4)).map(|_| random.spread(2e3, 20e6)).collect();
        for (index, size) in sizes.iter().enumerate() {
            fs::write(dir.join(format!("{index}.txt")), vec![b'a'; *size]).unwrap();
        }
        let measure = Measure::start();
        for index in 0..sizes.len() {
            request += 1;
            let mut body = Vec::new();
            encode(&Value::Array(vec![Value::Int(100), Value::Int(request), text("remoteFilesystem"), text("readFile")]), &mut body);
            encode(&Value::Array(vec![uri(&dir.join(format!("{index}.txt")))]), &mut body);
            client.send(1, &body);
        }
        let received: usize = sizes.iter().map(|_| client.wait_for(1)).sum();
        let result = measure.end();
        assert!(received > sizes.iter().sum());
        result
    })
}

// ---------- Ctrl+P ----------

fn list_files(root: PathBuf, project: PathBuf) -> Case {
    let mut folders = vec![project.clone()];
    for depth in 0..2 {
        for parent in folders.clone().into_iter().skip(depth) {
            folders.extend(fs::read_dir(parent).unwrap().flatten().filter(|entry| entry.path().is_dir()).map(|entry| entry.path()));
        }
    }
    folders.sort();
    folders.dedup();
    let search = Search::new(&root);
    Box::new(move |random| {
        let args = ["--files", "--hidden", "--case-sensitive", "--no-require-git", "--no-ignore", "--no-config"];
        // Uno de cada cuatro casos, el proyecto entero.
        let chosen: Vec<&PathBuf> = if random.range(0, 3) == 0 { vec![&project] } else { (0..random.range(1, 3)).map(|_| &folders[random.range(0, folders.len() - 1)]).collect() };
        let chosen: Vec<Json> = chosen.iter().enumerate().map(|(index, path)| json!({ "path": path, "name": format!("c{index}"), "args": args })).collect();
        let request = Value::Array(vec![Value::Json(json!({ "folders": chosen, "cacheKey": "clave", "pattern": random.word(1, 5), "limit": 512 }))]);
        let measure = Measure::start();
        let found = search.call("files", request).unwrap();
        let result = measure.end();
        drop(found);
        search.call("clear", Value::Array(vec![text("clave")])).unwrap();
        result
    })
}

fn keep_lists(root: PathBuf) -> Case {
    let search = Search::new(&root);
    Box::new(move |random| {
        let lists: Vec<String> = (0..random.range(1, 3))
            .map(|_| {
                let folder = format!("src\\{}\\{}\\", random.word(3, 12), random.word(3, 20));
                (0..random.spread(500.0, 60_000.0)).map(|_| format!("{folder}{}.ts\n", random.word(4, 30))).collect()
            })
            .collect();
        // El mensaje recibido tambien cuenta: se crea ya medido, sin espacio de sobra.
        let measure = Measure::start();
        let lists = Value::Array(lists.iter().map(|list| text(list)).collect());
        search.call("keep", Value::Array(vec![text("clave"), lists])).unwrap();
        let result = measure.end();
        search.call("clear", Value::Array(vec![text("clave")])).unwrap();
        result
    })
}

// ---------- Un `npm install` con la carpeta vigilada ----------

fn write_files(dir: &Path, count: usize, seed: u64) {
    let mut random = Random(seed);
    let mut written = 0;
    while written < count {
        let mut folder = if random.range(0, 9) == 0 { dir.join("src") } else { dir.join("node_modules").join(random.word(3, 14)) };
        for _ in 0..random.range(0, 4) {
            folder.push(random.word(2, 12));
        }
        fs::create_dir_all(&folder).unwrap();
        for _ in 0..random.range(1, 12) {
            fs::write(folder.join(random.word(3, 16) + ".js"), "x").unwrap();
            written += 1;
        }
    }
    fs::write(dir.join("fin.txt"), "x").unwrap();
}

fn watch(dir: PathBuf) -> Case {
    let channel = FsChannel::new();
    let mut turn = 0;
    Box::new(move |random| {
        turn += 1;
        let dir = dir.join(format!("v{turn}"));
        fs::create_dir_all(&dir).unwrap();
        let dir = PathBuf::from(dir.canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\"));
        let mut excludes: Vec<&str> = vec![
            "**/.git/objects/**", "**/.git/subtree-cache/**", "**/.hg/store/**", "**/dist/**", "**/target/**", "**/.venv/**",
            "**/__pycache__/**", "*.log", "build/**", "**/.cache/**", "**/coverage/**", "**/tmp", "**/out/*/**", "vendor",
        ];
        for index in (1..excludes.len()).rev() {
            excludes.swap(index, random.range(0, index));
        }
        excludes.truncate(random.range(1, 14));
        excludes.insert(random.range(0, excludes.len()), "**/node_modules/**");
        let (sent, received) = mpsc::channel();
        let sink = Arc::new(move |value: Value| {
            if value.into_json().as_array().is_some_and(|events| events.iter().any(|event| event["resource"]["path"].as_str().is_some_and(|path| path.ends_with("/fin.txt")))) {
                let _ = sent.send(());
            }
            true
        });
        let subscription = channel.listen("fileChange", Value::Array(vec![text("medir")]), sink).unwrap();
        let options = Value::Json(json!({ "recursive": true, "excludes": excludes }));
        channel.call("watch", Value::Array(vec![text("medir"), text("1"), uri(&dir), options])).unwrap();
        let (count, seed) = (random.range(200, 1500), random.next());
        let measure = Measure::start();
        let status = Command::new(std::env::current_exe().unwrap()).arg("escribir").arg(&dir).args([count.to_string(), seed.to_string()]).status().unwrap();
        assert!(status.success());
        let seen = received.recv_timeout(Duration::from_secs(20)).is_ok();
        let result = measure.end();
        drop(subscription);
        let _ = fs::remove_dir_all(&dir);
        if seen { result } else { json!({ "error": "sin aviso" }) }
    })
}

// ---------- Varios archivos a la vez ----------

fn read_together(dir: PathBuf) -> Case {
    const SIZE: usize = 16 * 1024 * 1024;
    for index in 0..8 {
        fs::write(dir.join(format!("{index}.bin")), vec![index as u8; SIZE]).unwrap();
    }
    let channel = FsChannel::new();
    Box::new(move |random| {
        let block = random.range(16, 256) * 1024;
        let files: Vec<(i32, usize)> = (0..random.range(2, 8))
            .map(|index| {
                let Value::Int(fd) = channel.call("open", Value::Array(vec![uri(&dir.join(format!("{index}.bin")))])).unwrap() else { panic!() };
                (fd, random.spread(1e6, SIZE as f64))
            })
            .collect();
        let measure = Measure::start();
        thread::scope(|scope| {
            for &(fd, size) in &files {
                let channel = &channel;
                scope.spawn(move || {
                    for at in (0..size).step_by(block) {
                        channel.call("read", Value::Array(vec![Value::Int(fd), Value::Int(at as i32), Value::Int(block as i32)])).unwrap();
                    }
                });
            }
        });
        let result = measure.end();
        for (fd, _) in files {
            channel.call("close", Value::Array(vec![Value::Int(fd)])).unwrap();
        }
        result
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args[1] == "escribir" {
        return write_files(Path::new(&args[2]), args[3].parse().unwrap(), args[4].parse().unwrap());
    }
    // <escenario> <carpeta propia> <carpeta con ripgrep> <proyecto>
    let dir = PathBuf::from(&args[2]);
    fs::create_dir_all(&dir).unwrap();
    let mut case = match args[1].as_str() {
        "abrir" => open_files(dir),
        "listar" => list_files(PathBuf::from(&args[3]), PathBuf::from(&args[4])),
        "guardar-lista" => keep_lists(PathBuf::from(&args[3])),
        "vigilar" => watch(dir),
        "leer-a-la-vez" => read_together(dir),
        other => panic!("escenario desconocido: {other}"),
    };
    for seed in std::io::stdin().lines() {
        let result = case(&mut Random(seed.unwrap().trim().parse().unwrap()));
        println!("{result}");
    }
}
