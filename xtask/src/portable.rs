//! `cargo xtask portable` (PLAN § 6, M4): the static binary, run in bare distro containers,
//! gives the same JSON as the host build on every corpus artifact, each within the time limit.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::replay;

pub const TARGET: &str = "x86_64-unknown-linux-musl";
const IMAGES: [&str; 2] = [
    "docker.io/library/ubuntu:22.04",
    "registry.fedoraproject.org/fedora:44",
];
const LIMIT: Duration = Duration::from_secs(10);

/// One run of the tool: what it printed, how it exited and how long that took.
struct Run {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
    time: Duration,
}

fn run_tool(command: &mut Command) -> Result<Run, String> {
    let start = Instant::now();
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {command:?}: {e}"))?;
    Ok(Run {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        time: start.elapsed(),
    })
}

/// Why `other` does not match the host's run, if it does not. A run that could not check the
/// artifact never matches, even where both failed alike.
fn difference(host: &Run, other: &Run) -> Option<String> {
    for run in [host, other] {
        if !matches!(run.code, Some(0 | 1)) || run.stdout.is_empty() {
            return Some(format!("exit {:?}: {}", run.code, run.stderr));
        }
    }
    if host.code != other.code {
        return Some(format!("exit {:?}, host {:?}", other.code, host.code));
    }
    (host.stdout != other.stdout).then(|| "the JSON differs from the host's".to_owned())
}

/// A static binary names no library and asks for no loader.
fn check_static(tool: &Path) -> Result<u64, String> {
    let data = std::fs::read(tool).map_err(|e| format!("{}: {e}", tool.display()))?;
    let info = shiplint::elf::parse(&data)?.ok_or("the built tool is not an executable")?;
    let interpreter = data.windows(9).any(|w| w == b"/ld-musl-");
    if !info.needed.is_empty() || interpreter {
        return Err(format!("{}: not statically linked", tool.display()));
    }
    Ok(data.len() as u64)
}

fn pull(image: &str) -> Result<(), String> {
    let exists = Command::new("podman")
        .args(["image", "exists", image])
        .status()
        .map_err(|e| format!("cannot run podman: {e}"))?;
    if exists.success() {
        return Ok(());
    }
    replay::run_quietly(
        Command::new("podman").args(["pull", "--quiet", "--arch=amd64", image]),
        &format!("podman pull {image}"),
    )
}

fn in_container(image: &str, cache: &Path, tool: &Path, artifact: &Path) -> Command {
    let mut command = Command::new("podman");
    command
        .args(["run", "--rm", "--network=none", "--arch=amd64"])
        .args(["--pull=never", "--security-opt", "label=disable"])
        .arg(format!("--volume={}:/corpus:ro", cache.display()))
        .arg(format!("--volume={}:/shiplint:ro", tool.display()))
        .args(["--workdir=/corpus", image, "/shiplint"])
        .args(["check", "--format", "json"])
        .arg(artifact);
    command
}

pub fn run(corpus: &Path, cache: Option<PathBuf>) -> Result<(), String> {
    let inputs = replay::inputs(corpus, cache)?;
    let host_tool = replay::build_tool(&inputs.repo, None)?;
    let static_tool = replay::build_tool(&inputs.repo, Some(TARGET))?;
    let size = check_static(&static_tool)?;
    println!("static binary: {size} bytes, {}", static_tool.display());
    for image in IMAGES {
        pull(image)?;
    }

    let mut failed = 0;
    let mut slowest = [Duration::ZERO; 3];
    for artifact in &inputs.artifacts {
        // The same relative path everywhere, since the report prints it.
        let host = run_tool(
            Command::new(&host_tool)
                .current_dir(&inputs.cache)
                .args(["check", "--format", "json"])
                .arg(artifact),
        )?;
        let mut times = vec![host.time];
        let mut problems = Vec::new();
        for image in IMAGES {
            let mut command = in_container(image, &inputs.cache, &static_tool, artifact);
            let other = run_tool(&mut command)?;
            times.push(other.time);
            if let Some(why) = difference(&host, &other) {
                problems.push(format!("{image}: {why}"));
            }
        }
        if times.iter().any(|t| *t >= LIMIT) {
            problems.push(format!("took {} s or more", LIMIT.as_secs()));
        }
        for (slowest, time) in slowest.iter_mut().zip(&times) {
            *slowest = (*slowest).max(*time);
        }
        let times: Vec<String> = times
            .iter()
            .map(|t| format!("{:.2}", t.as_secs_f64()))
            .collect();
        println!(
            "{} {} s  {}",
            if problems.is_empty() { "ok  " } else { "FAIL" },
            times.join(" / "),
            artifact.display()
        );
        for problem in &problems {
            println!("       {problem}");
        }
        failed += usize::from(!problems.is_empty());
    }

    println!(
        "\n{} artifacts, {failed} failed. Slowest: host {:.2} s, {} {:.2} s, {} {:.2} s \
         (a container's time includes starting it)",
        inputs.artifacts.len(),
        slowest[0].as_secs_f64(),
        IMAGES[0],
        slowest[1].as_secs_f64(),
        IMAGES[1],
        slowest[2].as_secs_f64(),
    );
    if failed > 0 || inputs.artifacts.is_empty() {
        return Err("the static binary does not pass".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(code: i32, stdout: &str) -> Run {
        Run {
            code: Some(code),
            stdout: stdout.as_bytes().to_vec(),
            stderr: String::new(),
            time: Duration::ZERO,
        }
    }

    #[test]
    fn runs_match_only_when_both_checked_and_agree() {
        assert!(difference(&result(1, "{}"), &result(1, "{}")).is_none());
        assert!(difference(&result(1, "{}"), &result(1, "{ }")).is_some());
        assert!(difference(&result(0, "{}"), &result(1, "{}")).is_some());
        // The same failure on both sides is not a match.
        assert!(difference(&result(2, ""), &result(2, "")).is_some());
        assert!(difference(&result(0, ""), &result(0, "")).is_some());
    }
}
