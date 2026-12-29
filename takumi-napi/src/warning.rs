//! Takumi's warnings, printed with `console.warn` on the JS thread.

use std::{mem::take, ptr, sync::Arc};

use arc_swap::ArcSwapOption;
use napi::{
  Env,
  bindgen_prelude::*,
  sys,
  threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use takumi_bindings_common::warning::{WarningLog, report};
use takumi_core::diagnostics::{self, Warning};

use crate::pool::install;

type Receiver = FunctionRef<FnArgs<(String, String)>, ()>;

/// Carries a render's warnings from the pool back to the JS thread.
pub struct Reported<T> {
  task: T,
  receiver: Option<Receiver>,
  warnings: Vec<Warning>,
}

fn deliver(env: &Env, receiver: &Receiver, warnings: Vec<Warning>) {
  if let Ok(callback) = receiver.borrow_back(env) {
    report(warnings, |code, message| {
      let _ = callback.call((code.to_owned(), message).into());
    });
  }
}

impl<T: Task> Reported<T> {
  pub(crate) fn start(
    env: Env,
    options: Option<Object>,
    signal: Option<AbortSignal>,
    read: impl FnOnce() -> Result<T>,
  ) -> Result<AsyncTask<Self>> {
    let receiver: Option<Receiver> = match options {
      Some(options) => options.get_named_property("reportWarning")?,
      None => None,
    };
    let task = if let Some(receiver) = &receiver {
      let (task, warnings) = diagnostics::collect(read);
      deliver(&env, receiver, warnings);
      task?
    } else {
      read()?
    };
    Ok(AsyncTask::with_optional_signal(
      Self {
        task,
        receiver,
        warnings: Vec::new(),
      },
      signal,
    ))
  }

  fn flush(&mut self, env: &Env) {
    if let Some(receiver) = &self.receiver {
      deliver(env, receiver, take(&mut self.warnings));
    }
  }
}

impl<T: Task> Task for Reported<T> {
  type Output = T::Output;
  type JsValue = T::JsValue;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| {
      if self.receiver.is_none() {
        return diagnostics::logged(|| self.task.compute());
      }
      let (result, warnings) = diagnostics::collect(|| self.task.compute());
      self.warnings = warnings;
      result
    })
  }

  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue> {
    self.flush(&env);
    self.task.resolve(env, output)
  }

  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    self.flush(&env);
    self.task.reject(env, error)
  }
}

/// Calls into the JS thread with a warning, without keeping its event loop alive.
type PrintWarning = ThreadsafeFunction<String, (), String, Status, false, true>;

/// The function warnings logged on any thread reach a live JS thread through.
static PRINT: ArcSwapOption<PrintWarning> = ArcSwapOption::const_empty();

/// Prints takumi's warnings, such as an unsupported CSS property, with `console.warn`.
pub(crate) fn forward_warnings(env: &Env) -> Result<()> {
  if PRINT.load().is_some() {
    return Ok(());
  }

  let print = Arc::new(
    env
      .create_function_from_closure("printTakumiWarning", |ctx| {
        // A `console.warn` that throws must not fail the render that logged the warning.
        let _ = console_warn(ctx.env, ctx.first_arg()?);

        Ok(())
      })?
      .build_threadsafe_function()
      .weak::<true>()
      .callee_handled::<false>()
      .build()?,
  );

  PRINT.store(Some(Arc::clone(&print)));
  // An exiting environment, such as a worker thread, takes its function back, so the next renderer
  // in a live one installs its own.
  env.add_env_cleanup_hook(Some(print), |print| {
    PRINT.compare_and_swap(&print, None);
  })?;
  WarningLog::install(send);

  Ok(())
}

fn send(message: String) {
  if let Some(print) = PRINT.load().as_ref() {
    print.call(message, ThreadsafeFunctionCallMode::NonBlocking);
  }
}

fn console_warn(env: &Env, message: String) -> Result<()> {
  let console: Object = env.get_global()?.get_named_property("console")?;
  let warn: Function<String, Unknown> = console.get_named_property("warn")?;

  if let Err(error) = warn.apply(console, message) {
    let mut exception = ptr::null_mut();

    // SAFETY: `env` is the live environment of this JS thread, where the failed call left its
    // exception pending.
    unsafe { sys::napi_get_and_clear_last_exception(env.raw(), &mut exception) };

    return Err(error);
  }

  Ok(())
}
