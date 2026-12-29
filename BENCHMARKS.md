# Proxik Benchmarks: Rust (`main`) vs Blood (`blood`)

Comparison between the Rust implementation (`v2.0.6`, branch `main`, 15 Cargo dependencies) and the zero-dependency Blood rewrite (`blood 0.0.25`, branch `blood`, pure `std`).

## Test Environment

- **Platform**: macOS on Apple Silicon (`arm64`)
- **Rust build**: `cargo build --release` (`opt-level = 3`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`)
- **Blood build**: `blood build -o /tmp/proxik-blood` (`blood 0.0.25`, pure `std`)
- **Throughput test**: 100 MiB streamed through a local loopback (`127.0.0.1`) proxy tunnel (SOCKS5 `CONNECT` and HTTP `CONNECT`) to a local TCP sink.

## Results

| Metric | Rust (`2.0.6`, 15 crates) | Blood (`0.0.25`, 0 external deps) | Delta |
|---|---:|---:|---|
| **Clean release build** | `27.82 s` | **`4.15 s`** | **6.7× faster** |
| **Typecheck (`check`)** | `~1.5 s` (`cargo check`) | **`0.67 s`** (`blood check`) | **~2.2× faster** |
| **Binary size (raw)** | `1.70 MiB` (`1 740.5 KiB`) | **`0.81 MiB` (`833.8 KiB`)** | **2.1× smaller** |
| **Binary size (`gzip -9`)** | `867.0 KiB` | **`399.8 KiB`** | **2.2× smaller** |
| **CLI startup (`--version`, 50× avg)** | `8.81 ms` | **`5.10 ms`** | **1.7× faster** |
| **SOCKS5 `CONNECT` throughput (100 MiB)** | `1 107.3 MiB/s` | **`1 388.3 MiB/s`** | **+25% faster** |
| **HTTP `CONNECT` throughput (100 MiB)** | `966.9 MiB/s` | **`1 378.9 MiB/s`** | **+43% faster** |
| **Memory RSS (idle)** | **`2.88 MiB`** (`2 880 KiB`) | `5.25 MiB` (`5 248 KiB`) | Rust lower |
| **Memory RSS (peak during 100 MiB transfer)** | **`3.07 MiB`** (`3 072 KiB`) | `5.50 MiB` (`5 504 KiB`) | Rust lower |
| **Source code size** | `2 810` lines (14 files) | **`2 448` lines** (9 files) | **-362 lines** |

## Notes

- **Why Blood is higher on idle RSS**: the Blood `inbound.blood` listener pre-spawns a fixed pool of 64 worker tasks per port (`Channel<Fd>`), whereas Tokio spawns lightweight async tasks on demand.
- **Why Blood is faster on HTTP `CONNECT` & SOCKS5 throughput**: the Blood version uses a minimal non-blocking `std.sys.Poll` (`kqueue`/`epoll`) 16 KiB copy loop without `hyper`/`tokio` abstraction layers.
- **Production readiness**: Blood `0.0.25` is early pre-alpha with no backwards-compatibility guarantees before `1.0`. The `main` branch (Rust) remains the recommended production build.
