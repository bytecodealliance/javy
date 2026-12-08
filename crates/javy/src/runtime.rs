// use crate::quickjs::JSContextRef;
use super::from_js_error;
#[cfg(feature = "json")]
use crate::apis::json;
use crate::{
    BytecodeStripping, Config,
    apis::{console, random, stream_io, text_encoding},
    config::{JSIntrinsics, JavyIntrinsics},
};

use anyhow::{Result, anyhow};
use rquickjs::{
    Context, Module, Runtime as QRuntime, WriteOptions,
    context::{Intrinsic, intrinsic},
};
use std::mem::ManuallyDrop;

/// A JavaScript Runtime.
///
/// Javy's [`Runtime`] holds a [`rquickjs::Runtime`] and [`rquickjs::Context`],
/// and provides accessors these two propoerties which enable working with
/// [`rquickjs`] APIs.
pub struct Runtime {
    /// The QuickJS context.
    // We use `ManuallyDrop` to avoid incurring in the cost of dropping the
    // `rquickjs::Context` and its associated objects, which takes a substantial
    // amount of time.
    //
    // This assumes that Javy is used for short-lived programs where the host
    // will collect the instance's memory when execution ends, making these
    // drops unnecessary.
    //
    // This might not be suitable for all use-cases, so we'll make this
    // behaviour configurable.
    context: ManuallyDrop<Context>,
    /// The inner QuickJS runtime representation.
    // Read above on the usage of `ManuallyDrop`.
    inner: ManuallyDrop<QRuntime>,
    /// Which optional information is omitted from compiled bytecode.
    bytecode_stripping: BytecodeStripping,
}

impl Runtime {
    /// Creates a new [Runtime].
    pub fn new(config: Config) -> Result<Self> {
        let rt = ManuallyDrop::new(QRuntime::new()?);
        let bytecode_stripping = config.bytecode_stripping;

        let context = Self::build_from_config(&rt, config)?;
        Ok(Self {
            inner: rt,
            context,
            bytecode_stripping,
        })
    }

    fn build_from_config(rt: &QRuntime, cfg: Config) -> Result<ManuallyDrop<Context>> {
        let cfg = cfg.validate()?;
        let intrinsics = &cfg.intrinsics;
        let javy_intrinsics = &cfg.javy_intrinsics;

        rt.set_gc_threshold(cfg.gc_threshold);
        rt.set_memory_limit(cfg.memory_limit);
        rt.set_max_stack_size(cfg.max_stack_size);

        let context = Context::base(rt)?;

        // We use `Context::with` to ensure that there's a proper lock on the
        // context, making it totally safe to add the intrinsics below.
        context.with(|ctx| {
            // We always set Random given that the principles around snapshotting and
            // random are applicable when using Javy from the CLI (the usage of
            // Wizer from the CLI is not optional).
            // NB: Users of Javy as a crate are welcome to switch this config,
            // however note that the usage of a custom `Random` implementation
            // should not affect the output of `Math.random()`.
            random::register(ctx.clone()).expect("registering `random` APIs to succeed");

            if intrinsics.contains(JSIntrinsics::DATE) {
                unsafe { intrinsic::Date::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::EVAL) {
                unsafe { intrinsic::Eval::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::REGEXP_COMPILER) {
                unsafe { intrinsic::RegExpCompiler::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::REGEXP) {
                unsafe { intrinsic::RegExp::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::JSON) {
                unsafe { intrinsic::Json::add_intrinsic(ctx.as_raw()) }
            }

            #[cfg(feature = "json")]
            if cfg.simd_json_builtins {
                json::register(ctx.clone()).expect("registering JSON builtins to succeed");
            }

            if intrinsics.contains(JSIntrinsics::PROXY) {
                unsafe { intrinsic::Proxy::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::MAP_SET) {
                unsafe { intrinsic::MapSet::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::TYPED_ARRAY) {
                unsafe { intrinsic::TypedArrays::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::PROMISE) {
                unsafe { intrinsic::Promise::add_intrinsic(ctx.as_raw()) }
            }

            if intrinsics.contains(JSIntrinsics::TEXT_ENCODING) {
                text_encoding::register(ctx.clone())
                    .expect("registering TextEncoding APIs to succeed");
            }

            if intrinsics.contains(JSIntrinsics::WEAK_REF) {
                unsafe { intrinsic::WeakRef::add_intrinsic(ctx.as_raw()) };
            }

            if intrinsics.contains(JSIntrinsics::PERFORMANCE) {
                unsafe { intrinsic::Performance::add_intrinsic(ctx.as_raw()) };
            }

            console::register(ctx.clone(), cfg.log_stream, cfg.err_stream)
                .expect("registering console to succeed");

            if javy_intrinsics.contains(JavyIntrinsics::STREAM_IO) {
                stream_io::register(ctx.clone())
                    .expect("registering StreamIO functions to succeed");
            }
        });

        Ok(ManuallyDrop::new(context))
    }

    /// A reference to the inner [Context].
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Resolves all the pending jobs in the queue.
    ///
    /// Stops at the first job that fails and returns an error describing the
    /// exception the job raised.
    pub fn resolve_pending_jobs(&self) -> Result<()> {
        if self.inner.is_job_pending() {
            self.context().with(|cx| {
                cx.drain_jobs().map_err(|e| match e.into_value(&cx) {
                    // Rethrow the retained exception so it is formatted the
                    // same way as exceptions from evaluating code.
                    Ok(exception) => from_js_error(cx.clone(), cx.throw(exception)),
                    // The exception is no longer available (for example, it
                    // was evicted from rquickjs's bounded queue of failures).
                    Err(_) => anyhow!(e),
                })
            })?;
        }

        Ok(())
    }

    /// Returns true if there are pending jobs in the queue.
    pub fn has_pending_jobs(&self) -> bool {
        self.inner.is_job_pending()
    }

    fn bytecode_write_options(&self) -> WriteOptions {
        match self.bytecode_stripping {
            BytecodeStripping::None => WriteOptions::default(),
            BytecodeStripping::Source => WriteOptions {
                strip_source: true,
                ..WriteOptions::default()
            },
            // QuickJS stores source code in its debug-information block, so
            // stripping debug information necessarily strips source as well.
            BytecodeStripping::SourceAndDebug => WriteOptions {
                strip_source: true,
                strip_debug: true,
                ..WriteOptions::default()
            },
        }
    }

    /// Compiles the given module to bytecode.
    pub fn compile_to_bytecode(&self, name: &str, contents: &str) -> Result<Vec<u8>> {
        self.context()
            .with(|this| {
                Module::declare(this.clone(), name, contents)?.write(self.bytecode_write_options())
            })
            .map_err(|e| self.context().with(|cx| from_js_error(cx.clone(), e)))
    }
}

impl Default for Runtime {
    /// Returns a [`Runtime`] with a default configuration.
    ///
    /// # Panics
    /// This function panics if there is an error setting up the runtime.
    fn default() -> Self {
        Self::new(Config::default()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::Runtime;
    use crate::{BytecodeStripping, Config};

    #[test]
    fn resolve_pending_jobs_reports_job_exception() {
        let runtime = Runtime::default();
        runtime.context().with(|cx| {
            // Promise reaction jobs turn catchable exceptions into
            // rejections, so use an uncatchable `InternalError` to make the
            // job itself fail.
            cx.eval::<(), _>(
                "Promise.resolve().then(() => { throw new InternalError('job failed'); });",
            )
            .unwrap();
        });
        let err = runtime.resolve_pending_jobs().unwrap_err();
        let err = err.to_string();
        assert!(err.contains("job failed"), "unexpected error: {err}");
        // The stack of the exception should be included.
        assert!(err.contains("eval_script:1"), "unexpected error: {err}");
    }

    #[test]
    fn bytecode_write_options_follow_config() {
        let mut config = Config::default();
        config.bytecode_stripping(BytecodeStripping::None);
        let options = Runtime::new(config).unwrap().bytecode_write_options();
        assert!(!options.strip_source);
        assert!(!options.strip_debug);

        let mut config = Config::default();
        config.bytecode_stripping(BytecodeStripping::Source);
        let options = Runtime::new(config).unwrap().bytecode_write_options();
        assert!(options.strip_source);
        assert!(!options.strip_debug);

        let mut config = Config::default();
        config.bytecode_stripping(BytecodeStripping::SourceAndDebug);
        let options = Runtime::new(config).unwrap().bytecode_write_options();
        assert!(options.strip_source);
        assert!(options.strip_debug);
    }
}
