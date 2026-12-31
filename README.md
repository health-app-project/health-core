# health-core

Rust core for a personal health app. The library exposes `core_version()`, `generate_database_key()` and the encrypted `HealthDatabase` to Kotlin through UniFFI.

## Build for Android

Install [Rustup](https://rustup.rs/) and [Android NDK r28c](https://github.com/android/ndk/wiki/Unsupported-Downloads#r28c) (`28.2.13676358`). Set `ANDROID_NDK_HOME` to the NDK installation directory, using a path without spaces. Rustup reads `rust-toolchain.toml` to install the pinned Rust toolchain and the four Android targets. Perl with its core modules and Make are required to build SQLCipher and OpenSSL from source.

From the repository root, install [cargo-ndk](https://github.com/bbqsrc/cargo-ndk/releases/tag/v4.1.2) and the [UniFFI generator](https://mozilla.github.io/uniffi-rs/latest/tutorial/foreign_language_bindings.html).

```sh
cargo install --locked --version 4.1.2 cargo-ndk
cargo install --locked --version 0.31.2 --features cli --bin uniffi-bindgen uniffi
```

Build the libraries and generate the Kotlin bindings with:

```sh
cargo ndk -t armeabi-v7a -t arm64-v8a -t x86 -t x86_64 --platform 21 \
  -o target/android/jniLibs build --locked --release --lib &&
uniffi-bindgen generate \
  --language kotlin --out-dir target/android/kotlin --no-format --metadata-no-deps \
  target/android/jniLibs/arm64-v8a/libcore_ffi.so
```

The command writes `libcore_ffi.so` to each ABI directory under `target/android/jniLibs/` and generates `target/android/kotlin/uniffi/core_ffi/core_ffi.kt`. Kotlin callers use `coreVersion()`.

## License

[GNU Affero General Public License v3.0](LICENSE)
