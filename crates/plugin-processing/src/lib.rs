use anyhow::{Result, bail};
use std::{borrow::Cow, fs};
use walrus::{
    FunctionId, ImportKind, MemoryId, Module, ValType,
    ir::{MemArg, StoreKind, UnaryOp},
};
use wasmparser::{Parser, Payload};
use wasmtime::{Engine, Linker, Store};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wizer::Wizer;

/// Extract core module if it's a component, then run wasm-opt and Wizer to
/// initialize a plugin.
pub async fn initialize_plugin(wasm_bytes: &[u8]) -> Result<Vec<u8>> {
    initialize_plugin_helper(wasm_bytes, false).await
}

/// Extract core module if it's a component, then run wasm-opt and Wizer to
/// initialize a plugin deterministically.
///
/// Uses fixed clocks, deterministic RNG (via
/// [`deterministic-wasi-ctx`](https://crates.io/crates/deterministic-wasi-ctx)),
/// and single-threaded compilation during Wizer pre-initialization so that
/// identical input always produces identical output.
///
/// **Security note:** This replaces both `secure_random` and
/// `insecure_random` with a seeded PRNG. WASI random APIs must not be
/// relied upon for cryptographic security when this is enabled.
pub async fn initialize_plugin_with_determinism(wasm_bytes: &[u8]) -> Result<Vec<u8>> {
    initialize_plugin_helper(wasm_bytes, true).await
}

async fn initialize_plugin_helper(wasm_bytes: &[u8], determinism: bool) -> Result<Vec<u8>> {
    let wasm_bytes = extract_core_module_if_necessary(wasm_bytes)?;
    let wasm_bytes = optimize_module(&wasm_bytes)?;
    let wasm_bytes = preinitialize_module(&wasm_bytes, determinism).await?;
    Ok(wasm_bytes)
}

/// Extracts core plugin module from a plugin component.
pub fn extract_core_module_if_necessary(wasm_bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    let is_component = Parser::is_component(wasm_bytes);
    if !is_component && !Parser::is_core_wasm(wasm_bytes) {
        bail!("Expected Wasm module or component, received unknown file type");
    }
    if !is_component {
        return Ok(wasm_bytes.into());
    }

    let wasm_bytes = extract_core_module(wasm_bytes)?;
    let wasm_bytes = strip_wasi_p2_imports(&wasm_bytes)?;
    Ok(wasm_bytes.into())
}

fn extract_core_module(component_bytes: &[u8]) -> Result<Vec<u8>> {
    let parser = Parser::new(0);

    for payload in parser.parse_all(component_bytes) {
        if let Payload::ModuleSection {
            parser,
            unchecked_range,
        } = payload?
        {
            let start = usize::try_from(unchecked_range.start)?;
            let end = usize::try_from(unchecked_range.end)?;
            // wasmparser reports this range straight from the section's length
            // header and does not check it against the buffer, so a crafted
            // component can point it past the end. Validate before slicing.
            let module_bytes = component_bytes
                .get(start..end)
                .ok_or_else(|| anyhow::anyhow!("module section range is out of bounds"))?;
            let mut extract_this_module = false;
            for payload in parser.parse_all(module_bytes) {
                match payload? {
                    Payload::ExportSection(exports) => {
                        for export in exports {
                            let export = export?;
                            if export.name == "invoke" {
                                extract_this_module = true;
                                break;
                            }
                        }
                    }
                    _ => continue,
                }
            }
            if extract_this_module {
                return Ok(module_bytes.to_vec());
            }
        }
    }

    anyhow::bail!("No module with export named `invoke` found in component");
}

/// The WASI preview 2 interface wasi-libc uses to implement `getentropy`.
const WASI_RANDOM_MODULE_PREFIX: &str = "wasi:random/random@";
const GET_RANDOM_BYTES: &str = "get-random-bytes";

fn strip_wasi_p2_imports(wasm_bytes: &[u8]) -> Result<Vec<u8>> {
    let mut module = walrus::Module::from_buffer(wasm_bytes)?;
    let wasi_p2_imports = module
        .imports
        .iter()
        .filter_map(|import| match import.kind {
            ImportKind::Function(id)
                if import.module.starts_with("wasi:") || import.name == "adapter_close_badfd" =>
            {
                let is_get_random_bytes = import.module.starts_with(WASI_RANDOM_MODULE_PREFIX)
                    && import.name == GET_RANDOM_BYTES;
                Some((id, is_get_random_bytes))
            }
            _ => None,
        })
        .collect::<Vec<(FunctionId, bool)>>();

    for (import, is_get_random_bytes) in wasi_p2_imports {
        if is_get_random_bytes {
            replace_get_random_bytes(&mut module, import)?;
            continue;
        }
        let results = module
            .types
            .get(module.funcs.get(import).ty())
            .results()
            .to_vec();
        module.replace_imported_func(import, |(builder, _)| {
            let mut func_body = builder.func_body();
            for result in results {
                match result {
                    ValType::I32 => {
                        func_body.i32_const(0);
                    }
                    ValType::I64 => {
                        func_body.i64_const(0);
                    }
                    ValType::F32 => {
                        func_body.f32_const(0.0);
                    }
                    ValType::F64 => {
                        func_body.f64_const(0.0);
                    }
                    ValType::V128 | ValType::Ref(_) => {
                        func_body.unreachable();
                    }
                }
            }
        })?;
    }
    Ok(module.emit_wasm())
}

/// Replaces `wasi:random/random#get-random-bytes` with a function that
/// returns a list of zeroed bytes of the requested length.
///
/// wasi-libc implements `getentropy` with this import and exits the program if
/// the returned list does not have the requested length, so the generic stub
/// that leaves the return area untouched cannot be used. QuickJS calls
/// `getentropy` when creating a runtime and a context to seed its hash
/// functions, which means every plugin needs this to succeed.
///
/// Always returning zeros keeps plugin initialization deterministic. QuickJS
/// mixes the bytes with fixed constants so zeroed bytes still produce usable
/// hash seeds.
///
/// Like a real host, the list is allocated with the module's exported
/// `cabi_realloc` since wasi-libc frees it with `free`.
fn replace_get_random_bytes(module: &mut Module, import: FunctionId) -> Result<()> {
    let ty = module.types.get(module.funcs.get(import).ty());
    if ty.params() != [ValType::I64, ValType::I32] || !ty.results().is_empty() {
        bail!("Unexpected signature for `{GET_RANDOM_BYTES}` import");
    }
    let cabi_realloc = module.exports.get_func("cabi_realloc").map_err(|_| {
        anyhow::anyhow!(
            "Plugin must export `cabi_realloc` to stub `{GET_RANDOM_BYTES}`, which is used to \
             seed QuickJS"
        )
    })?;
    let memory = exported_memory(module)?;
    let list_ptr = module.locals.add(ValType::I32);

    module.replace_imported_func(import, |(body, args)| {
        let (len, ret_area) = (args[0], args[1]);
        // list_ptr = cabi_realloc(0, 0, 1, len)
        body.i32_const(0)
            .i32_const(0)
            .i32_const(1)
            .local_get(len)
            .unop(UnaryOp::I32WrapI64)
            .call(cabi_realloc)
            .local_set(list_ptr);
        // memory.fill(list_ptr, 0, len)
        body.local_get(list_ptr)
            .i32_const(0)
            .local_get(len)
            .unop(UnaryOp::I32WrapI64)
            .memory_fill(memory);
        // A `list<u8>` is returned as a pointer followed by a length.
        body.local_get(ret_area).local_get(list_ptr).store(
            memory,
            StoreKind::I32 { atomic: false },
            MemArg {
                align: 4,
                offset: 0,
            },
        );
        body.local_get(ret_area)
            .local_get(len)
            .unop(UnaryOp::I32WrapI64)
            .store(
                memory,
                StoreKind::I32 { atomic: false },
                MemArg {
                    align: 4,
                    offset: 4,
                },
            );
    })?;
    Ok(())
}

fn exported_memory(module: &Module) -> Result<MemoryId> {
    module
        .exports
        .iter()
        .find_map(|export| match export.item {
            walrus::ExportItem::Memory(id) if export.name == "memory" => Some(id),
            _ => None,
        })
        .ok_or_else(|| anyhow::anyhow!("Plugin must export a memory named `memory`"))
}

fn optimize_module(wasm_bytes: &[u8]) -> Result<Vec<u8>> {
    let temp_dir = tempfile::tempdir()?;
    let infile = temp_dir.path().join("infile.wasm");
    fs::write(&infile, wasm_bytes)?;
    let outfile = temp_dir.path().join("outfile.wasm");
    wasm_opt::OptimizationOptions::new_opt_level_3() // Aggressively optimize for speed.
        .shrink_level(wasm_opt::ShrinkLevel::Level0) // Don't optimize for size at the expense of performance.
        .debug_info(false)
        .run(&infile, &outfile)?;
    let optimized_wasm_bytes = fs::read(outfile)?;
    Ok(optimized_wasm_bytes)
}

async fn preinitialize_module(wasm_bytes: &[u8], deterministic: bool) -> Result<Vec<u8>> {
    let engine = Engine::default();
    let mut builder = WasiCtxBuilder::new();
    builder.inherit_stderr();
    if deterministic {
        deterministic_wasi_ctx::add_determinism_to_wasi_ctx_builder(&mut builder);
    }
    let wasi = builder.build_p1();
    let mut store = Store::new(&engine, wasi);

    Ok(Wizer::new()
        .init_func("initialize-runtime")
        .keep_init_func(true)
        .run(&mut store, wasm_bytes, async |store, module| {
            let engine = store.engine();
            let mut linker = Linker::new(engine);
            wasmtime_wasi::p1::add_to_linker_async(&mut linker, |cx| cx)?;
            linker.define_unknown_imports_as_traps(module)?;
            let instance = linker.instantiate_async(store, module).await?;
            Ok(instance)
        })
        .await?)
}

#[cfg(test)]
mod tests {
    use super::{extract_core_module_if_necessary, strip_wasi_p2_imports};
    use anyhow::Result;
    use wasmtime::{Engine, Instance, Module, Store};

    #[test]
    fn get_random_bytes_is_replaced_with_zeroed_list() -> Result<()> {
        // `cabi_realloc` is a bump allocator starting at 1024 and that memory
        // is pre-filled with non-zero bytes to check the stub zeroes it.
        let wasm = wat::parse_str(
            r#"
            (module
              (import "wasi:random/random@0.2.12" "get-random-bytes"
                (func $get_random_bytes (param i64 i32)))
              (memory (export "memory") 1)
              (data (i32.const 1024) "\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff\ff")
              (global $next (mut i32) (i32.const 1024))
              (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
                (local $ptr i32)
                global.get $next
                local.set $ptr
                global.get $next
                local.get 3
                i32.add
                global.set $next
                local.get $ptr)
              (func (export "run")
                i64.const 16
                i32.const 64
                call $get_random_bytes))
            "#,
        )?;
        let wasm = strip_wasi_p2_imports(&wasm)?;

        let engine = Engine::default();
        let module = Module::new(&engine, wasm)?;
        assert_eq!(0, module.imports().len());
        let mut store = Store::new(&engine, ());
        let instance = Instance::new(&mut store, &module, &[])?;
        instance
            .get_typed_func::<(), ()>(&mut store, "run")?
            .call(&mut store, ())?;

        let memory = instance.get_memory(&mut store, "memory").unwrap();
        let data = memory.data(&store);
        let ptr = u32::from_le_bytes(data[64..68].try_into()?) as usize;
        let len = u32::from_le_bytes(data[68..72].try_into()?) as usize;
        assert_eq!(1024, ptr);
        assert_eq!(16, len);
        assert!(data[ptr..ptr + len].iter().all(|&b| b == 0));
        Ok(())
    }

    #[test]
    fn module_section_length_past_end_is_rejected() {
        // A component whose core module section declares a length that runs
        // past the end of the buffer. wasmparser hands back the declared range
        // without checking it against the input, so slicing with it directly
        // used to panic.
        let bytes = [
            0x00, 0x61, 0x73, 0x6d, // "\0asm"
            0x0d, 0x00, 0x01, 0x00, // component preamble
            0x01, // core module section id
            0x10, // declared section length (16 bytes) with no content following
        ];
        let err = extract_core_module_if_necessary(&bytes)
            .expect_err("malformed module section should be an error, not a panic");
        assert!(err.to_string().contains("out of bounds"), "{err}");
    }
}
