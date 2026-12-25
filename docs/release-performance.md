# Release performance

Open the release run summary for a breakdown by target. The comparison uses the previous successful release workflow on main, including draft builds. Start delay includes scheduling after metadata validation. Job time includes setup, compilation, packaging, artifact upload and cache save. The six jobs run in parallel. The last one to finish gates assembly.

A restored cache can be a partial key match. A miss means the Rust cache action explicitly reported no entry. Missing logs produce an unknown result. Older macOS runs combined compilation and packaging, so their separate durations are blank. Signing and notarization are part of bundle time.

To inspect a completed run with an authenticated GitHub CLI and Python 3.9 or later, set the run ID and run the reporter.

```sh
GITHUB_REPOSITORY=athasdev/athas GITHUB_RUN_ID=49108907882 python3 scripts/release/performance.py
```

## Cache retention

CI and release jobs restore their own Rust caches. Only main writes them. Release jobs restore before applying the release version. After CI, web deploy and release runs on main, the maintenance workflow drops superseded dependency hashes within each main cache family, platform, toolchain and cache format. It never checks out the triggering commit. GitHub can still evict entries during a build or after inactivity.

## Unsigned experiments

Run **Release benchmark** from main for one target. Each variant uses a fresh runner, builds the app and CLI, reports compile time and app bytes, and saves Cargo's HTML timings for seven days. The workflow has no publishing or signing steps.

| Experiment | Variants |
| --- | --- |
| profiles | Shipping profile, 8 and 16 codegen units with thin LTO, and LTO off with 1 unit |
| cache | Cold baseline and a read-only restore of the matching GitHub release cache |
| cache-with-r2 | Same pair plus sccache backed by a private R2 bucket |

For R2, use a private bucket named `athas-build-cache` and secrets `CLOUDFLARE_ACCOUNT_ID`, `BENCH_R2_ACCESS_KEY_ID` and `BENCH_R2_SECRET_ACCESS_KEY`. Scope the S3 credentials to that bucket. Benchmark entries live under `bench/<platform>/`. Set a lifecycle rule for that prefix to bound storage. The release workflow never consumes these entries.

Repeat on the same commit. Prime R2 once and verify hits and errors in the following runs. Check the GitHub restore log for a real hit. Include cache setup and restore when comparing job times. Compare medians across several runs and check startup, memory and binary size before changing a shipping profile.
