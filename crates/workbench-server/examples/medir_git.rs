//! Temporal: cada lectura de Git en Rust contra la misma con `git.exe`, en orden al azar y hasta que se estabiliza.
//! Uso: medir_git <repositorio con historial> <repositorio con muchos archivos>
use serde_json::{Value as Json, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use workbench_server::{channel::Channel, git::Git, value::Value};

struct Case {
    name: String,
    root: String,
    command: &'static str,
    request: Json,
    git: Vec<String>,
    input: String,
}

fn git(root: &str, args: &[String], input: &str) -> (bool, Vec<u8>) {
    let mut child = Command::new("git").args(args).current_dir(root).env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    (output.status.success(), output.stdout)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (history, files) = (args[1].clone(), args[2].clone());
    let head = String::from_utf8(git(&history, &["rev-parse".into(), "HEAD".into()], "").1).unwrap().trim().to_owned();
    let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let case = |name: &str, root: &str, command, request, git: &str, input: &str| Case { name: name.into(), root: root.into(), command, request, git: words(git), input: input.into() };
    let mut cases = vec![
        case("cambios, muchos archivos", &files, "status", json!({}), "status -z -uall", ""),
        case("cambios, repo mediano", &history, "status", json!({}), "status -z -uall", ""),
        case("historial, 50 commits", &history, "log", json!({ "refs": ["HEAD"], "count": 50, "stats": true }), "log -z --format=%H%n%aN%n%aE%n%at%n%ct%n%P%n%D%n%B --shortstat --diff-merges=first-parent -n50 --topo-order --decorate=full --stdin", "HEAD"),
        case("ramas y etiquetas", &history, "refs", json!({}), "for-each-ref", ""),
        case("rama actual", &history, "branch", json!({ "name": "HEAD_BRANCH" }), "for-each-ref --ignore-case --format=%(refname)%(upstream:track) refs/heads/HEAD_BRANCH", ""),
        case("contenido de un archivo", &history, "content", json!({ "ref": head, "path": "Cargo.toml" }), &format!("show --textconv {head}:Cargo.toml"), ""),
        case("ignorados, 100 rutas", &files, "ignored", json!({ "paths": (0..100).map(|i| format!("src/nuevo{i}.js")).collect::<Vec<_>>() }), "check-ignore -v -z --stdin", &(0..100).map(|i| format!("src/nuevo{i}.js\0")).collect::<String>()),
        case("buscar novedades", &history, "upToDate", json!({}), "fetch", ""),
    ];
    let code = String::from_utf8(git(&history, &words("ls-files *.rs"), "").1).unwrap();
    let mut code: Vec<&str> = code.lines().collect();
    code.sort_by_key(|path| std::cmp::Reverse(std::fs::metadata(format!("{history}/{path}")).map_or(0, |file| file.len())));
    let (large, medium) = (code[0], code[code.len() / 8]);
    for path in ["Cargo.toml", "CHANGELOG.md", large, medium] {
        cases.push(case(&format!("autor, {path}"), &history, "blame", json!({ "ref": head, "path": path }), &format!("blame --root --incremental {head} -- {path}"), ""));
    }
    let branch = String::from_utf8(git(&history, &words("branch --show-current"), "").1).unwrap().trim().to_owned();

    let server = Git::default();
    let mut seed = 1u64;
    let mut lines = Vec::new();
    for mut case in cases {
        for arg in &mut case.git {
            *arg = arg.replace("HEAD_BRANCH", &branch);
        }
        if case.command == "branch" {
            case.request["name"] = json!(branch);
        }
        case.request["root"] = json!(case.root);
        let rust = || server.call(case.command, Value::Array(vec![Value::Json(case.request.clone())]));
        if let Err(error) = rust() {
            lines.push(format!("{}: Rust no responde: {}", case.name, error.message));
            continue;
        }
        git(&case.root, &case.git, &case.input);
        let (mut ratios, mut times, start) = (Vec::new(), (Vec::new(), Vec::new()), Instant::now());
        let half = loop {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let time_rust = || { let start = Instant::now(); std::hint::black_box(rust().is_ok()); start.elapsed().as_secs_f64() * 1000.0 };
            let time_git = || { let start = Instant::now(); std::hint::black_box(git(&case.root, &case.git, &case.input)); start.elapsed().as_secs_f64() * 1000.0 };
            let (ours, theirs) = if seed >> 63 == 0 { let ours = time_rust(); (ours, time_git()) } else { let theirs = time_git(); (time_rust(), theirs) };
            ratios.push((ours / theirs).ln());
            times.0.push(ours);
            times.1.push(theirs);
            let count = ratios.len() as f64;
            let mean = ratios.iter().sum::<f64>() / count;
            let half = 1.96 * (ratios.iter().map(|ratio| (ratio - mean).powi(2)).sum::<f64>() / (count - 1.0).max(1.0) / count).sqrt();
            if ratios.len() >= 30 && half < 0.02 || start.elapsed() > Duration::from_secs(120) {
                break half;
            }
        };
        let median = |mut times: Vec<f64>| { times.sort_by(f64::total_cmp); times[times.len() / 2] };
        let change = (ratios.iter().sum::<f64>() / ratios.len() as f64).exp() * 100.0 - 100.0;
        lines.push(format!("{}: git.exe {:.1} ms, Rust {:.1} ms, {change:+.0}% (+-{:.1}%, {} casos)", case.name, median(times.1), median(times.0), half * 100.0, ratios.len()));
    }
    println!("{}", lines.join("\n"));
    println!("::notice title=Git en Rust::{}", lines.join("%0A"));
}
