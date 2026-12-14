//! Controlled local reads only. All fixtures are generated in private temporary
//! directories. No external input paths, downloads, provider or server needed.
use super::*;
use serde_json::json;
use std::{
    collections::HashMap, fs::File, os::unix::fs::MetadataExt, process::Command, time::Instant,
};

const MIB: u64 = 1024 * 1024;
const BANDS: [u64; 3] = [4, 32, 128];
const MODES: [&str; 7] = [
    "read",
    "sha256",
    "blake3",
    "ed2k",
    "sha256_ed2k",
    "blake3_ed2k",
    "probe",
];

struct Clip {
    path: PathBuf,
    band: u64,
    format: &'static str,
    size: u64,
    modified: std::time::SystemTime,
    reference: HashMap<&'static str, String>,
}

fn generate(cmd: &mut Command, path: &std::path::Path) {
    let result = cmd.arg(path).output().unwrap();
    assert!(result.status.success(), "synthetic media generation failed");
}

fn ffmpeg() -> Command {
    let path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("ffmpeg"))
        .find(|path| path.is_file())
        .expect("run in the development shell with ffmpeg");
    let mut cmd = Command::new(path);
    cmd.env_clear().args(["-nostdin", "-v", "error"]);
    cmd
}

fn fixtures(tree: &Fixture) -> Vec<Clip> {
    let seed = tree.0.join("seed.mkv");
    let sub = tree.0.join("sample.srt");
    fs::write(&sub, "1\n00:00:00,000 --> 00:00:01,000\nExample\n").unwrap();
    generate(
        ffmpeg().args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880",
            "-t",
            "2",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "1:a",
            "-metadata:s:a:0",
            "language=jpn",
            "-metadata:s:a:1",
            "language=eng",
            "-c:v",
            "mpeg4",
            "-q:v",
            "3",
            "-threads",
            "2",
            "-c:a",
            "aac",
        ]),
        &seed,
    );
    for root in ["a", "b"] {
        fs::create_dir(tree.0.join(root)).unwrap();
    }
    let mut clips = vec![];
    for band in BANDS {
        let tail = tree.0.join(format!("a/{band}.mp4"));
        for (format, root, ext) in [
            ("mkv", "a", "mkv"),
            ("sub", "b", "mkv"),
            ("tail", "a", "mp4"),
            ("front", "b", "mp4"),
        ] {
            let path = tree.0.join(format!("{root}/{band}.{ext}"));
            let mut cmd = ffmpeg();
            if format == "front" {
                cmd.arg("-i").arg(&tail).args([
                    "-map",
                    "0",
                    "-c",
                    "copy",
                    "-movflags",
                    "+faststart",
                ]);
            } else {
                cmd.args(["-stream_loop", "-1", "-i"]).arg(&seed);
                if format == "sub" {
                    cmd.arg("-i").arg(&sub).args([
                        "-map",
                        "1:s",
                        "-max_interleave_delta",
                        "100000",
                    ]);
                }
                cmd.args(["-map", "0", "-c", "copy", "-fs"])
                    .arg((band * MIB).to_string());
            }
            generate(&mut cmd, &path);
            age(&path);
            File::open(&path).unwrap().sync_all().unwrap();
            let meta = fs::metadata(&path).unwrap();
            let size = meta.len();
            assert!((band * MIB..(band + 2) * MIB).contains(&size));
            assert!(meta.blocks() * 512 >= size, "requires allocated files");
            println!("clip {band} {format} {size} {}", meta.blocks() * 512);
            clips.push(Clip {
                path,
                band,
                format,
                size,
                modified: meta.modified().unwrap(),
                reference: HashMap::new(),
            });
        }
    }
    clips
}

fn record(clip: &mut Clip, key: &'static str, digest: String) {
    if let Some(prev) = clip.reference.insert(key, digest.clone()) {
        assert_eq!(prev, digest);
    }
}

async fn measure(clip: &mut Clip, mode: &str, trial: usize) {
    let file = File::open(&clip.path).unwrap();
    let start = Instant::now();
    let calls = if mode == "probe" {
        let tracks = probe::measure(file).await;
        assert_eq!(tracks.len(), if clip.format == "sub" { 4 } else { 3 });
        assert!(tracks
            .iter()
            .any(|t| t.kind == "video" && t.width == Some(1280) && t.height == Some(720)));
        for lang in ["ja", "en"] {
            assert!(tracks
                .iter()
                .any(|t| t.kind == "audio" && t.language.as_deref() == Some(lang)));
        }
        assert_eq!(
            tracks.iter().any(|t| t.kind == "subtitle"),
            clip.format == "sub"
        );
        0
    } else {
        let (strong, red, calls) = hashing::measure(file, clip.size, mode);
        if !strong.is_empty() {
            record(
                clip,
                if mode.starts_with("sha") {
                    "sha256"
                } else {
                    "blake3"
                },
                strong,
            );
        }
        if let Some(red) = red {
            record(clip, "ed2k", red);
        }
        assert_eq!(calls as u64, clip.size.div_ceil(256 * 1024) + 1);
        calls
    };
    println!(
        "timing {trial} {} {} {mode} {} {calls}",
        clip.band,
        clip.format,
        start.elapsed().as_nanos()
    );
}

async fn standalone(clips: &mut [Clip]) {
    // Warm both the tool and local page cache before the rotated passes.
    for clip in clips.iter() {
        let mut input = File::open(&clip.path).unwrap();
        assert_eq!(
            std::io::copy(&mut input, &mut std::io::sink()).unwrap(),
            clip.size
        );
        let file = File::open(&clip.path).unwrap();
        if let Some((bytes, seeks)) = probe::io_stats(file).await {
            println!("avio {} {} {bytes} {seeks}", clip.band, clip.format);
        }
    }
    for trial in 0..3 {
        for step in 0..MODES.len() {
            let mode = MODES[(step + trial * 3) % MODES.len()];
            println!("begin {mode} {trial}");
            for i in 0..clips.len() {
                let index = (i + trial * 5) % clips.len();
                measure(&mut clips[index], mode, trial).await;
            }
            println!("end {mode} {trial}");
        }
    }
    for clip in clips {
        assert_eq!(clip.reference.len(), 3);
    }
}

async fn inventory(state: &AppState) {
    for root in state.scanner.roots().unwrap() {
        request(state, &root.id, false).await.unwrap();
        let run = store::claim(state, root).await.unwrap().unwrap();
        execute(state, root, &run).await.unwrap();
    }
}

async fn drain(state: &AppState, root: &Root, start: Instant) {
    let mut first = true;
    loop {
        let Some(job) = probe::next(state, root).await.unwrap() else {
            break;
        };
        probe::process(state, root, job).await.unwrap();
        if first {
            println!("tracks {} {}", root.id, start.elapsed().as_micros());
            first = false;
        }
        let task = hashing::claim(state, root).await.unwrap().unwrap();
        hashing::process(state, root, task).await.unwrap();
    }
}

// Drive the actual processors directly. Two-worker trials intentionally bypass
// the production global permits, using separate roots and a shared writer.
async fn workflow(
    tree: &Fixture,
    clips: &[Clip],
    trial: usize,
    workers: usize,
    ed2k: bool,
    limit: u32,
) {
    let scratch = Fixture::new();
    let mut state = scale::database(&scratch).await;
    let roots = ["a", "b"].map(|id| {
        json!({"id":id,"path":tree.0.join(id),"probe":true,
        "hash_mib_per_second":limit,"ed2k":ed2k})
    });
    state.scanner = Scanner::parse(&json!(roots).to_string());
    let roots = state.scanner.roots().unwrap();
    for root in roots {
        store::register(&state, root).await.unwrap();
    }
    scale::seed_library(&state).await;
    inventory(&state).await;
    state
        .db
        .execute_unprepared("UPDATE file_observation SET observed_at=observed_at-120")
        .await
        .unwrap();
    inventory(&state).await;
    for root in roots {
        verify(&state, &root.id, crate::HashAction::Start)
            .await
            .unwrap();
    }
    let total = clips.len() as i64;
    assert_eq!(
        count(&state, "media_probe WHERE status='queued'").await,
        total
    );
    assert_eq!(count(&state, "hash_job").await, total);
    let group = if limit == 512 {
        "shared"
    } else if workers == 2 {
        "w2"
    } else {
        "w1"
    };
    let mode = format!("{group}_{}", if ed2k { "dual" } else { "strong" });
    for _ in 0..20 {
        scale::sample(&state, "idle").await;
    }
    let (done, mut stop) = tokio::sync::oneshot::channel();
    println!("begin {mode} {trial}");
    let start = Instant::now();
    let work = async {
        if workers == 1 {
            for root in roots {
                drain(&state, root, start).await;
            }
        } else {
            tokio::join!(
                drain(&state, &roots[0], start),
                drain(&state, &roots[1], start)
            );
        }
        let elapsed = start.elapsed();
        done.send(()).unwrap();
        elapsed
    };
    let requests = async {
        loop {
            scale::sample(&state, &mode).await;
            tokio::select! {
                _=&mut stop=>break,
                _=tokio::time::sleep(Duration::from_millis(10))=>{}
            }
        }
    };
    let (elapsed, ()) = tokio::join!(work, requests);
    println!("end {mode} {trial}");
    println!("workflow {trial} {mode} {}", elapsed.as_micros());
    assert_eq!(
        count(&state, "media_probe WHERE status='ready'").await,
        total
    );
    assert_eq!(
        count(&state, "media_stream").await,
        total * 3 + BANDS.len() as i64
    );
    assert_eq!(count(&state, "hash_job").await, 0);
    assert_eq!(count(&state, "observation_content").await, total);
    assert_eq!(count(&state, "media_content").await, total);
    for clip in clips {
        let row = state
            .db
            .query_one_raw(store::sql(
                "SELECT c.digest,d.digest AS red FROM media_content c
            LEFT JOIN media_digest d ON c.id=d.content_id AND d.algorithm='ed2k' AND d.variant='red'
            WHERE c.size=? AND c.digest=?",
                [
                    (clip.size as i64).into(),
                    clip.reference["blake3"].clone().into(),
                ],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<Option<String>>("", "red").unwrap(),
            ed2k.then(|| clip.reference["ed2k"].clone())
        );
    }
    inventory(&state).await;
    for root in roots {
        verify(&state, &root.id, crate::HashAction::Start)
            .await
            .unwrap();
        assert!(probe::next(&state, root).await.unwrap().is_none());
    }
    assert_eq!(count(&state, "hash_job").await, 0);
    assert_eq!(count(&state, "story_episode").await, 0);
    entity::identity::check_integrity(&state.db).await.unwrap();
    state.db.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "generates about 660 MiB of local media and runs the release throughput matrix"]
async fn controlled_bytes() {
    let tree = Fixture::new();
    let mut clips = fixtures(&tree);
    standalone(&mut clips).await;
    // Compare two roots with the same aggregate allowance as one reader,
    // then with the full per-root allowance to distinguish pacing effects.
    let modes = [
        (1, false, 1024),
        (1, true, 1024),
        (2, false, 512),
        (2, true, 512),
        (2, false, 1024),
        (2, true, 1024),
    ];
    for trial in 0..3 {
        for i in 0..modes.len() {
            let (workers, ed, limit) = modes[(i + 2 * trial) % modes.len()];
            workflow(&tree, &clips, trial, workers, ed, limit).await;
        }
    }
    for clip in clips {
        let meta = fs::metadata(clip.path).unwrap();
        assert_eq!(
            (meta.len(), meta.modified().unwrap()),
            (clip.size, clip.modified)
        );
    }
}
