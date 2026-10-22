//! `--record <dir>`: every rendered frame as a numbered PNG (`frame_000001.png`, ...). PNG encoding runs on a worker
//! thread; a short queue keeps the game from running far ahead of the disk.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

use zengine_core::{log_error, log_info};

/// Frames waiting for the encoder; beyond that the frame loop waits.
const QUEUE: usize = 4;

/// A frame for the encoder: file, width, height, RGBA (top row first).
type Frame = (PathBuf, u32, u32, Vec<u8>);

pub struct Recorder {
    dir: PathBuf,
    fps: i32,
    frames: usize,
    queue: Option<SyncSender<Frame>>,
    worker: Option<JoinHandle<usize>>,
}

impl Recorder {
    /// Creates `dir` and the encoder thread; None (logged) when the folder cannot be made.
    pub fn start(dir: &Path, fps: i32) -> Option<Self> {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log_error!("--record: cannot create {}: {e}", dir.display());
            return None;
        }
        let (tx, rx) = sync_channel::<Frame>(QUEUE);
        let worker = std::thread::Builder::new()
            .name("record".into())
            .spawn(move || {
                let mut written = 0;
                for (path, w, h, px) in rx {
                    if zengine_assets::save_png(&path, w, h, &px) {
                        written += 1;
                    } else {
                        log_error!("--record: could not write {}", path.display());
                    }
                }
                written
            })
            .ok()?;
        log_info!("Recording frames to {} at {fps} fps of game time", dir.display());
        Some(Self { dir: dir.to_path_buf(), fps, frames: 0, queue: Some(tx), worker: Some(worker) })
    }

    /// Queues the next frame (`rgba`: `width` x `height`, top row first).
    pub fn push(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        self.frames += 1;
        let path = self.dir.join(format!("frame_{:06}.png", self.frames));
        if let Some(q) = &self.queue {
            let _ = q.send((path, width, height, rgba));
        }
    }

    /// Waits for the encoder and logs how to make a video of the frames.
    pub fn finish(&mut self) {
        drop(self.queue.take());
        let Some(worker) = self.worker.take() else { return };
        let written = worker.join().unwrap_or(0);
        log_info!(
            "Recorded {written} frames to {}; a video: ffmpeg -framerate {} -i \"{}\" -pix_fmt yuv420p video.mp4",
            self.dir.display(),
            self.fps,
            self.dir.join("frame_%06d.png").display()
        );
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}
