//! What several test files share, so that a run pays for it once.
#![allow(dead_code)] // no file uses all of it

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use nockmark_registry::http::AppState;
use nockmark_registry::kernel::RegistryKernel;
use nockmark_registry::verifier::Verifier;
use tokio::sync::Mutex;

type Kernels = (Arc<Mutex<RegistryKernel>>, Arc<Mutex<Verifier>>);

/// This test binary's registry kernel and proof verifier. Booting them takes
/// seconds and everything else in an [`AppState`] milliseconds, so the tests of a
/// file share one pair.
///
/// Nobody may submit a run to this registry kernel: every state of [`state_in`]
/// would have that row. A test that needs one boots [`state_with_own_kernel`].
fn kernels() -> Kernels {
    static KERNELS: OnceLock<Kernels> = OnceLock::new();
    KERNELS
        .get_or_init(|| {
            // On a runtime that outlives every test: each `#[tokio::test]` has its
            // own, and a kernel's tasks end with the runtime that booted it.
            let boot = std::thread::spawn(|| {
                let runtime: &'static tokio::runtime::Runtime =
                    Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
                runtime.block_on(async {
                    let kernel = boot_kernel().await;
                    let verifier = Verifier::boot().await.unwrap();
                    (Arc::new(Mutex::new(kernel)), Arc::new(Mutex::new(verifier)))
                })
            });
            boot.join().expect("boot the shared kernels")
        })
        .clone()
}

/// A registry kernel with no runs, in a directory of its own.
async fn boot_kernel() -> RegistryKernel {
    let jam = concat!(env!("CARGO_MANIFEST_DIR"), "/../tock/assets/registry.jam");
    let dir = leak(tempfile::tempdir().unwrap());
    RegistryKernel::boot(Path::new(jam), &dir).await.unwrap()
}

/// `dir`, never deleted: a kernel's checkpoints live there, and deleting it under
/// the running NockApp aborts the process.
fn leak(dir: tempfile::TempDir) -> PathBuf {
    dir.keep()
}

/// A registry with k = 2 and no runs: its own stores, limiter and economics, on the
/// shared kernels.
pub async fn state() -> AppState {
    state_in(tempfile::tempdir().unwrap()).await
}

/// The same with its stores in `dir`, which a test may have seeded first.
pub async fn state_in(dir: tempfile::TempDir) -> AppState {
    let (kernel, verifier) = kernels();
    AppState::with_kernels(kernel, verifier, &leak(dir), 2).unwrap()
}

/// [`state`] with a registry kernel of its own, for a test that submits runs to it.
pub async fn state_with_own_kernel() -> AppState {
    state_with_own_kernel_in(tempfile::tempdir().unwrap()).await
}

/// The same with its stores in `dir`.
pub async fn state_with_own_kernel_in(dir: tempfile::TempDir) -> AppState {
    // One boot at a time: each allocates a huge NockStack, and several at once
    // abort the process.
    static BOOT: Mutex<()> = Mutex::const_new(());
    let (_, verifier) = kernels();
    let _one = BOOT.lock().await;
    let kernel = Arc::new(Mutex::new(boot_kernel().await));
    AppState::with_kernels(kernel, verifier, &leak(dir), 2).unwrap()
}

/// Where `./verify` keeps the AI verifier contexts of one run. Building one takes
/// up to a minute, and two test files need each. Unset, every file builds its own.
fn kept_contexts() -> Option<PathBuf> {
    std::env::var_os("NOCKMARK_TEST_CONTEXTS").map(PathBuf::from)
}

fn copy_contexts(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.contains("verifier-context") && name.ends_with(".bin") {
            std::fs::copy(&path, to.join(name)).unwrap();
        }
    }
}

/// Put the contexts an earlier test file built into the data directory `dir`.
pub fn take_contexts(dir: &Path) {
    if let Some(kept) = kept_contexts() {
        copy_contexts(&kept, dir);
    }
}

/// Keep the contexts built in `dir` for the test files after this one.
pub fn keep_contexts(dir: &Path) {
    if let Some(kept) = kept_contexts() {
        copy_contexts(dir, &kept);
    }
}
