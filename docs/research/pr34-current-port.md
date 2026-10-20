# PR #34 (`ui-discovery-v82`) on current main: what was still needed

Base: `main` at 03025ba (PR #66 merged). The old branch's UI fix is 679d38b ("show a library window only under the root
request that made it"). Main already replaced its `window_owner` struct with a serial model (`list_serial`,
`loading_serial`, `owned_serial`, #46). Three gaps in that model were checked against the native code and fixed
narrowly. The rest of 679d38b was not ported.

## Ported (each has a host regression that fails on 03025ba)

| Gap on main | Proof | Fix |
|---|---|---|
| A legacy search's tracks were shown for any query (`family_ok`: `!l->present&&s->query[0]`) | `on_query` sends `search`. If native refuses it (`busy`), the reply's state is still the previous query's window. The next valid state set `page_visible` again, so the old query's rows showed under the new query, and Try again acted on them. Native echoes the query verbatim (`enrollment.rs` `Root::Search(query)` to `status.query`), and the UI refuses anything over 96 bytes, so an exact match is safe. | `family_ok` also requires `s->query == query`. |
| Admission was sticky (`loading_serial==list_serial` forever) | Every admitted job sets `state.error=None` (`enrollment.rs` dispatch, including Pause, Resume, Stop and Save). After a failed Albums root, native keeps the last good window: here, a search's `albums` category. A later Pause cleared the error, and the next settled STATUS made `owned_serial=list_serial`. The search's albums then showed as saved Albums. | Admission records `loading_generation` (the reply state's catalog generation; native increments it at admission) and `loading_instance`. It settles exactly once, on the first state that is not busy and is at or after that generation. Only a committed window from that settlement is owned: no error and phase `ready` (native's `Ok(Job::Library)` sets `ready`; a failed one sets `error`, and a later Pause or Save clears the error but leaves the phase and generation). Without the phase check, a failure the UI never polled (the Pause admitted before the next STATUS) still made the search's Albums category this list's window. A different list or instance drops the pending admission. |
| Ownership survived a new native instance | Catalog generation restarts with each instance, so a generation fence only makes sense per instance. The INFO branch that resets per-instance state (art failures, notices) did not reset ownership. | `owned_serial=0; admission_pending=false` in that branch. (`list_serial` is at least 1 whenever a library list is open.) |

About the third row: in practice, the new native's library can only hold windows that this UI asked it for. The reset is
defense-in-depth against any other socket client (for example `catctl`). It is also what makes the generation fence
sound. It adds no new state. A same-instance reconnect keeps the owned window (tested).

Tests (`ui/tests/spotify/geometry_test.c`):

- `query_ownership_flows`: a refused changed query shows the card (`S4-search-refused`), never the previous rows. Try
  again resends the field's query, and that query's own answer then shows.
- In `v82_flows`, after the #46 block:
  - A Pause-style error clear (phase still `error`) does not adopt the search's Albums category. With nothing shown and
    no error left to offer Try again, the list re-asks the root by itself exactly once (`reload_once`), and its own
    answer shows. This is not the explicit Try again button; the button is checked after `B5-albums-error` ("Try again restarts Albums").
  - The same race with the failure never polled: the first state after admission is settled, error-free, at the
    admitted generation, in phase `error`. Its rows are not adopted, the list re-asks once, and the true root then
    shows with no further ask.
  - A same-instance reconnect keeps the window.
  - A different-instance reconnect hides a look-alike window and asks the new native once. That native's answer
    shows.

On 03025ba with only the tests applied: 27 failures (9 checks × 3 font passes). The unpolled-failure regression was
added after review: on 61cbd85 with only that test it fails 6 times (2 checks × 3 font passes).

## Not ported

- Superseded on main:
  - the `window_owner` struct (replaced by the serial model above);
  - the card scroll-to-top (`render.c` `if(card&&lv_obj_get_scroll_y(list))`);
  - search error copy: "Couldn't search right now", from the newer error model;
  - Search's loading text: "Searching..." rather than "Loading playlists...".
- Copy only, left out as unrelated:
  - "Loading earlier..." for Previous (main shows the root's loading text);
  - "Couldn't load recently played" (main says "Couldn't load your library").

  These are candidates for a separate copy change.

## Evidence

- Host: `make -C ui/tests/spotify all` runs in a fresh output directory seeded with a copy of
  `build/riffnook-name/obj`. All suites pass, including sanitize (ASan, UBSan and the snprintf-overlap check). The run
  reports 516 scenes, 406758 checks and 0 failures. Worst touch clearance is 8.0 px, worst text clearance 8.5 px; the
  smallest target is 36 px and the smallest key cell 34x40.
- After the phase fix: `make -C ui/tests/spotify all OUT=$PWD/build/pr34-race -j8`, in a fresh directory seeded with
  `build/pr34-port-final/obj`. All suites pass, including sanitize. The run reports 516 scenes, 406773 checks and 0
  failures, with the same clearances. Before the fix, `make -C ui/tests/spotify run` with only the new test reported 6
  failures, all from the two unpolled-failure checks.
- MIPS: `scripts/build-ui.sh` built `mq_ui` and `diskos-artdec` without errors, both before and after the phase fix.
- Not done: device check, which belongs to the root session.
