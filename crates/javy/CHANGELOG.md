# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic
Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

### Changed

- Bumped rquickjs to 0.15.0. The bytecode format has changed in a breaking way.
- `Runtime::resolve_pending_jobs` now returns an error containing the message
  and stack of the exception raised by a failed job instead of a generic
  message.
- `Javy.IO.readSync` and `Javy.IO.writeSync` now bounds-check the supplied
  offset and length against the backing `ArrayBuffer` and return an error for an
  out-of-range or overflowing range instead of panicking. `readSync` no longer
  builds its mutable slice through raw FFI.
- `to_string_lossy` now returns `rquickjs::Result<String>` and returns
  `Error::Exception` if the engine runs out of memory converting the string.

### Fixed

- `to_string_lossy` no longer leaks the engine-allocated copy of the string it
  converts, and no longer constructs a slice from a null pointer when that
  allocation fails.
- `JSON.stringify` with `simd_json_builtins` enabled now propagates an
  exception thrown while looking up the top-level value's `toJSON` property
  (an accessor or proxy trap that throws) instead of dropping it and
  continuing.
- `JSON.parse` with `simd_json_builtins` enabled now throws a `SyntaxError`
  when passed `NaN`, `Infinity`, or `-Infinity` instead of returning the
  number unchanged, and returns `0` instead of `-0` when passed `-0`.
- `JSON.parse` with `simd_json_builtins` enabled now matches the built-in
  `JSON.parse` for `-0` in JSON text (previously parsed as `0`), out of range
  numbers such as `1e400` (previously a `SyntaxError`, now `Infinity`), and
  lone surrogate escapes such as `"\ud800"` (previously a `SyntaxError`).
  Input that the SIMD parser rejects is now re-parsed by the built-in
  `JSON.parse`, so error types and messages for invalid JSON match the
  built-in implementation.
- `TextDecoder.prototype.decode` now checks that the input is an `ArrayBuffer`
  or an `ArrayBufferView` before it reads `byteOffset` and `byteLength`.
  Passing `null` now throws a `TypeError`, and a `byteOffset` property set on an
  `ArrayBuffer` no longer changes the decoded result. The offset and length
  check for the backing buffer no longer overflows.

## [8.1.0] - 2026-07-30

### Added

- Added `Config::bytecode_stripping` to configure which optional information is
  retained when generating QuickJS bytecode. Source code is stripped by
  default; debug information is retained. Source stripping affects the output
  of `Function.prototype.toString()`.

## [8.0.0] - 2026-06-10

### Changed

- Bumped rquickjs to 0.12.0.

### Removed

- `big_int` on `Config`. `big_int` is enabled unconditionally.

## [7.0.0] - 2026-03-17

### Changed

- Bumped rquickjs to 0.11.0.

### Fixed

- Fixed memory leak in Serde deserializer implementation for RQuickJS values.

## [6.0.0] - 2025-11-12

### Removed

- `big_float`, `big_decimal`, and `string_normalize` on `Config`. For BigFloat
  and BigDecimal, there is no replacement. `string_normalize` is enabled
  unconditionally.

### Added

- `weak_ref` and `performance` on `Config`.

### Changed

- The QuickJS bytecode format has changed in a breaking way.

## [5.1.0] - 2025-10-06

### Added

- Support for `string_normalize` intrinsic (controlling `normalize` method on
  strings). `Config` now has a method for enabling and disabling the intrinsic.

## [5.0.0] - 2025-08-28

### Removed

- `export_alloc_fns` has been removed. This removes the implementation of
  exported `canonical_abi_realloc` and `canonical_abi_free` implementations
  since Javy will now rely on the component model defintions of these
  functions.

## [4.1.0] - 2025-07-24

### Added

- `Config` now supports setting a `log_stream` and `err_stream` to configure
  the destinations for `console.log` and `console.err`.

## [4.0.0] - 2025-01-08

### Removed

- `Javy.JSON.fromStdin` and `Javy.JSON.toStdout` APIs and `javy_json` method on
  `javy::Config`.

## [3.1.0] - 2024-11-27

### Added

- `gc_threshold`, `memory_limit`, and `max_stack_size` properties for `Config`.

### Fixed

- Addressed memory leak when registering `JSON.parse` and `JSON.stringify`
  functions.

## [3.0.2] - 2024-11-12

### Changed

- Misc dependency updates

## [3.0.1] - 2024-09-18

### Changed

- Updated `simd-json` to version that removes dependency on `lexical-core` with
  a security vulnerability.

### Fixed

- Circular dependency checks for the custom, SIMD-based, `JSON.stringify`
  (https://github.com/bytecodealliance/javy/pull/700)

## [3.0.0] - 2024-06-12

### Changed

- Introduce `rquickjs` to interface with QuickJS instead of `quickjs-wasm-rs`;
  this version no longer includes re-exports from `quickjs-wasm-rs`.
- `javy::serde::de::Deserializer` should now match `JSON.stringify`: non-JSON
  primitives are skipped in Objects and nullified in Arrays. 
- Introduce a faster implemementation for `JSON.parse` and `JSON.stringify`
  based on `simd-json`, `serde-json` and `serde-transcode`. Also introduce the
  `Javy.JSON` temporary helper namespace which contains helpers for working with
  JSON.

## [2.2.0] - 2024-01-31

### Fixed

- Missing documentation for `export_alloc_fns` feature and `alloc` functions.

### Changed

- Updated to 2023-12-09 release of QuickJS.

## [2.1.0] - 2023-09-11

### Added

- `alloc` module containing implementations of a realloc function and a free
  function.
- An `export_alloc_fns` crate feature which when enabled, will export
  `canonical_abi_realloc` and `canonical_abi_free` functions from your Wasm
  module.

### Fixed

- Documentation now builds on docs.rs.

## [2.0.0] - 2023-08-17

### Changed

- Update of `quickjs` types to use types in `quickjs-wasm-rs` 2.0.0.
- WASI SDK will be automatically downloaded at build time if
  `QUICKJS_WASM_SYS_WASI_SDK_PATH` environment variable is not set.

## [1.0.0] - 2023-05-16

Initial release
