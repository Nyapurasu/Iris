# Iris search index maintenance

Each volume owns its main index, checkpoint and change log. Windows owns the
NTFS journal. Clearing the Iris cache removes only Iris files.

## How updates reach search

The live journal, scheduled journal replay and folder watcher share the path
filter. It checks exclusions per item and groups ancestor checks by directory.
Events for a skipped directory itself still reach the worker so it can detect
when the directory becomes accessible. A newly accessible folder is listed
locally. A missing parent can be recovered by checking its ancestors, with at
most 512 candidate directories, 32 levels per chain and 256 metadata reads per
repair pass. Unresolved additions stay searchable in the overlay.

The optional Windows service can mark the intermediate name in a chain of
renames within a single USN batch using the volume's file reference number.
The client keeps the original invalidation whenever an existing entry or
concurrent update may need it. Older services and ordinary watchers continue
to report paths. The main index stores no file IDs.

## Persistence and recovery

* `index.bin` and `index.alt.bin` alternate so queries can keep a mapped
  snapshot open during a rewrite.
* `index.checkpoint` holds a baseline for the current snapshot. The reader
  accepts standalone `ARKECKP2` checkpoints and older compressed frames.
  Downgrading may require replay or rebuilding the index.
* `index.delta` holds append-only frames. Each frame includes
  changes, affected skipped folders and the corresponding journal positions.
  A generation identifier, base key, frame number, length and CRC32 guard
  against stale, reordered, truncated or damaged frames. The `IRISCK03`
  payload shares parent paths within each record set. Frames below 4 KiB
  stay uncompressed. Larger frames keep zlib only when it saves at least
  10 percent. The high bit of the stored length indicates raw bytes.
* After 128 appends or 16 MiB the next write compacts the log. Removing
  overlay records or changing the main snapshot can also require a new
  baseline. The writer flushes and publishes the replacement before
  retiring the old log. A batch replacing at least three quarters of
  128 or more live records can replace an existing log immediately.
  Slower recovery or redundant records can trigger earlier compaction
  once the log reaches 64 KiB and the cooldown expires.

Recovery stops at the last valid frame. The next write replaces a damaged
log. A continuous journal can replay changes from the saved position. When
no usable journal remains, changes after the last durable frame require a
directory scan. The journal cursor never advances for discarded batches
pending a successful walk.

## When the main index changes

The merge threshold depends on the size of the volume index. Attempts count
distinct paths observed since the last attempt, including changes to old
records. A queued merge checks the threshold again when it runs. The
checkpoint preserves the separation between attempted and new records
across restarts.

An automatic merge normally waits 15 minutes after a successful write.
Attempts with no effective change or very low yield can skip the write and
back off for 1, 5, 15 and then 60 minutes. Explicitly restoring an excluded
folder can commit it immediately. Lost events, journal discontinuity and
user-requested rebuilds have their own recovery paths.

## Search and background work

Search reads one immutable pair of main index and overlay. Readers share
the overlay until a concurrent writer needs a separate revision. Name masks
are built on demand starting at 2,000 additions. At 20,000 additions each
mask lookup tests 64 names at once. The final matcher checks spelling and
filters. Only the highest ranking overlay hits receive paths and highlights.
Narrowing caches retain at most 4 MiB of IDs per mode and volume.

Startup checks excluded and blocked paths before scheduling missing-parent
probes for an idle tick. Managed external volumes skip optional prefetch.
Other volumes check resource availability between 8 MiB chunks. Small
folders can share a scan slot on an idle disk. A file transfer or high
disk load reduces that allowance to one folder. Fast mode bypasses pacing.

Active queries and disk contention defer automatic merges. On volumes with
continuous journal coverage the periodic write threshold can grow from
20,000 changes or 10 minutes to 40,000 changes or 20 minutes. This delay
does not apply to watcher-only volumes or explicit saves at exit.

## Verification on Windows

Run `cargo nextest run -p iris-core -p iris-indexd -p iris-app --lib`.
The service integration tests need a Windows session that permits named pipes.
The regression tests use temporary cache directories and simulated volumes.
For a physical drive test, monitor the size and timestamps of the three cache
files alongside the log messages about skipped and completed folds. Verify
search results after a restart and compare actual disk write volume under
the same workload.

Run `cargo test -p iris-core --lib index_overlay_speed -- --ignored --nocapture`
for the synthetic search benchmark. It reports main-index time separately
from first and repeated overlay lookups at five sizes up to ten million
items. Use the same build profile and workload for comparisons.
