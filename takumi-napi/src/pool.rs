//! An owned rayon thread pool that is joined on N-API teardown.
//!
//! rayon's global pool spawns detached daemon workers and never joins them. On
//! Windows, `ExitProcess` force-terminates them mid-flight during process exit,
//! faulting with `0xC0000005` (#763). This pool keeps its workers'
//! [`JoinHandle`]s and joins them from an env cleanup hook, so none are alive
//! when the process exits. All parallel work runs through [`install`].

use std::{
  panic::{AssertUnwindSafe, catch_unwind},
  sync::{Arc, Mutex, MutexGuard, PoisonError},
  thread::{Builder, JoinHandle, yield_now},
};

use napi::{Env, Error, Result};
use rayon::{ThreadPool, ThreadPoolBuilder};
use takumi_core::layout::node::RENDER_STACK_SIZE;

/// The pool and its workers' handles, joined once the pool is dropped.
struct Pool {
  pool: ThreadPool,
  handles: Vec<JoinHandle<()>>,
}

impl Pool {
  /// Builds an owned pool whose worker `JoinHandle`s are retained for joining.
  fn build(threads: usize) -> Option<Self> {
    let mut handles = Vec::new();

    // `spawn_handler` is `FnMut` and called synchronously during `build`, so the
    // handles can be collected without interior mutability.
    let pool = ThreadPoolBuilder::new()
      .num_threads(threads)
      .stack_size(RENDER_STACK_SIZE)
      .spawn_handler(|thread| {
        let mut builder = Builder::new();
        if let Some(name) = thread.name() {
          builder = builder.name(name.to_owned());
        }
        if let Some(size) = thread.stack_size() {
          builder = builder.stack_size(size);
        }
        handles.push(builder.spawn(|| thread.run())?);
        Ok(())
      })
      .build();
    let Ok(pool) = pool else {
      for handle in handles {
        let _ = handle.join();
      }
      return None;
    };

    Some(Self { pool, handles })
  }

  /// Drops the pool so its workers exit, then joins them.
  fn join(self) {
    drop(self.pool);
    for handle in self.handles {
      let _ = handle.join();
    }
  }
}

static SHARED: Mutex<Option<Arc<Pool>>> = Mutex::new(None);

fn shared() -> MutexGuard<'static, Option<Arc<Pool>>> {
  SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The current pool, built again if a previous N-API environment shut it down on its own teardown.
fn pool() -> Option<Arc<Pool>> {
  let mut shared = shared();

  if shared.is_none() {
    *shared = Pool::build(0).or_else(|| Pool::build(1)).map(Arc::new);
  }
  shared.clone()
}

/// Runs `op` on the owned pool and returns a panic as an error, since N-API callbacks cannot unwind.
pub(crate) fn install<R: Send>(op: impl FnOnce() -> Result<R> + Send) -> Result<R> {
  let run = AssertUnwindSafe(|| match pool() {
    Some(pool) => pool.pool.install(op),
    None => Err(Error::from_reason("Could not start render workers")),
  });

  catch_unwind(run).unwrap_or_else(|panic| {
    let message = panic
      .downcast_ref::<String>()
      .map(String::as_str)
      .or_else(|| panic.downcast_ref::<&str>().copied())
      .unwrap_or("unknown cause");

    Err(Error::from_reason(format!("panicked: {message}")))
  })
}

/// Joins the pool's workers so none outlive the N-API environment, first waiting for any work
/// still in flight to let go of the pool.
fn shutdown() {
  let Some(mut pool) = shared().take() else {
    return;
  };

  loop {
    match Arc::try_unwrap(pool) {
      Ok(pool) => return pool.join(),
      Err(shared) => {
        pool = shared;
        yield_now();
      }
    }
  }
}

/// Joins the pool when the calling N-API environment tears down.
///
/// Registered per `Renderer`, not deduplicated: [`shutdown`] is idempotent, and
/// registering on every environment that builds a pool is what keeps a pool
/// rebuilt by one environment from outliving another's teardown.
pub(crate) fn register_cleanup(env: &Env) {
  let _ = env.add_env_cleanup_hook((), |_| shutdown());
}
