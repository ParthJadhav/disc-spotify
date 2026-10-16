# Read-only queue observation

Separate derivative of the existing `../catalog_status.c` and Python collector.
Default STATUS and `--completion` remain supported; `--queue-status` sends only
`{"v":7,"command":"queue_status"}`. No arbitrary request, playback, navigation,
login or account mutation is available. The C delta adds only that fixed request
and argument branch. Socket parent/ownership/mode/inode checks, root peer check,
750ms absolute deadline, pipe-only output and 8192-byte response cap are unchanged.

The Python collector validates the exact 12-field producer in
`../../functional-integration/spotify-queue/CONTRACT.md` and `queue_actor.rs`.
It retains only schema, queue kind/error enums, epoch/generation, booleans,
current presence and optional numeric duration. Titles, artists and instance IDs
are validated in memory and discarded. Unknown fields/enums, duplicate keys,
malformed metadata and inconsistent empty/pending queues fail closed. No raw
response or remote error text is printed or saved, including failures.

This is one observation. It does not assert identity continuity across separate
reads: the private instance is not exported or compared to INFO. ROOT must keep
its existing native process/boot identity fence before comparing generations.
Queue generation refers to playback, not the browse window; STATUS remains the
authority for PCM and player phase. `enabled=true,kind=none` is a valid empty
queue, distinct from a disabled feature. Duration can be null.

ROOT uses the existing SDK/container and temporary RAM deployment path. Compile
only this C source, using the same established target recipe (paths supplied by
ROOT's existing mounts):

```sh
/stage/sdk/bin/mipsel-linux-muslsf-gcc -O2 -Wall -Wextra -Werror -std=c11 -static -mips32r2 -msoft-float -mnan=2008 catalog_status.c -o catalog-status
```

After ROOT verifies and stages the binary under its private `/tmp` directory,
invoke the collector through the existing authenticated SSH master. The output
directory must not already exist:

```sh
python3 -I -B experiments/device-testing/queue-status/catalog_status.py --host root@DISC --control /private/tmp/EXISTING_MASTER --helper /tmp/ROOT_OWNED/catalog-status --queue-status --output /private/tmp/NEW_QUEUE_OBSERVATION
```

Omit `--queue-status` for STATUS, or replace it with `--completion`; modes are
mutually exclusive. Never invoke the C helper with raw output redirected to a
file or terminal; only this collector captures its response in memory. It saves
one sanitized `result.json` (0600) in the new private directory (0700), and prints
the same sanitized JSON. SSH and each remote observation are bounded to five
seconds; the helper's entire socket/output transaction remains 750ms.

Host parser/privacy checks, without SSH or target compilation:

```sh
python3 -I -B experiments/device-testing/queue-status/test_catalog_status.py
```

Target compilation and physical observations are ROOT-only and remain separate
from these host checks.
