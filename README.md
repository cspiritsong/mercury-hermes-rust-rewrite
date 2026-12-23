# B2a report: one unchanged SDK plugin in Mercury

This is the result of item B2a in `docs/plugin-sdk-plan.md`. It is a prototype for review. It is not wired for a release, and no pull request is open for it. AI agents wrote the code, the tests and this text.

**Tested on:** Linux x86_64, Python 3.14.9, pydantic 2.14.4, Rust 1.100.1. Upstream: Hermes agent commit `ce0bcaef`. Mercury base: `feature/plugin-sdk` at `90c29a54`. Mercury ships Python 3.13.18, so this code cannot run in a Mercury package today.

## Names in upstream text: closed

The upstream SDK has the word "Hermes" in names and in prose. The maintainer decided how Mercury treats it:

> Go with B. The repo policy (not the Pitlord policy) is to allow "Hermes" anywhere it's necessary for compatibility, so feel free to add the necessary exceptions for that. You'll have to update the Pitlord policy with the exceptions.

The branch applies that answer:

- **Names that a plugin or the wire depends on are the upstream names:** the module `hermes_sdk`, the `MemoryProvider` parameter `hermes_home`, the header `x-hermes-request-id` and the client header value `hermes`. No placeholder is left.
- **Prose in descriptions says Mercury.** 19 docstrings differ from upstream for this reason. [CHANGED-TEXT.md](results/CHANGED-TEXT.md) lists each one, whole, before and after. The comparison counts each one as a difference and exits 1.
- **One of the 19 names a command.** Upstream says `hermes cron`. Mercury has no terminal command for this, but it has the chat command `/cron`, so the text says `/cron`.
- **Five exact entries** are new in `tools/pitlord/naming-exceptions.json`, each for one literal in one file with count 1. `tools/pitlord/README.md` has the matching note. No pattern, limit or other policy changed.
- The generator stops if another upstream name would stay in its output.

## What works

One plugin with one tool and one `tool.before_call` guard runs, with no change to its source:

- in the real Hermes plugin loader and in a real Hermes agent turn,
- in the real Mercury plugin host and in a real Mercury engine turn,
- in `hermes_sdk.testing.TestHost`, as the third column.

The model in both turns is a scripted stand-in on the loopback. In the Mercury turn:

- The allowed call runs and gives `{"answer": 6}`.
- The guard blocks the second call, and the tool does not run.
- A guard that raises, or that gives an invalid answer, also blocks the call.
- When the user stops the turn, the running tool sees it.
- Cleanup runs once.

An independent plugin, `packing-list` (MIT), also runs. All its values are equal between Mercury and Hermes, also after a reload and with a second profile. This is an extra result, not a criterion.

## The nine criteria

| # | Criterion (short) | Result | Evidence |
|---|---|---|---|
| 1 | The unchanged plugin imports and activates, also in a `spawn` worker | PASS | `spawn_activation.py`. The same probe fails on the base |
| 2 | Unchanged `tools.py` with a Rust `ToolCall` and `Services`; about 20 signatures | PASS | 23 signatures, 299 parse cases and 10 refused declarations: 0 differences |
| 3 | Fields, `match`, `isinstance`, abstract base classes | PASS, with the 19 docstrings above | 15 classes in detail, then all 157 record classes with 21,186 construction cases: 0 differences outside the 19 docstrings |
| 4 | No new async crate, no change to the PyO3 rule | PASS | `Cargo.lock` has no change. Both Mercury checks pass, and both turn red with a planted violation |
| 5 | No Nous Python is copied, other than `tools.py` | PASS | The branch adds no Python file. `tools.py` is not in it either: the lab reads it from the Hermes checkout. The tables hold upstream docstrings as text |
| 6 | Rust lines against Python lines | MEASURED | See below |
| 7 | Hand-written Python, and Python in Rust strings | MEASURED | 0 lines of each in production code. The unit tests hold Python test scripts in strings |
| 8 | Clippy with warnings as errors; no `unsafe`, new `allow`, `unwrap` or `expect` | PASS | `cargo clippy --all-targets -- -D warnings` exits 0 on the branch, with and without the feature. It exits 101 on the base, for one old finding that commit 1 fixes. A planted finding turns it red. The new code has none of the forbidden forms |
| 9 | One tool and one guard through both loaders with a stand-in model, compared | PASS: it runs, and each difference is listed below | `loaders.py`, `turn.sh`. `TestHost` is the third column |

**Criterion 6.** Generated tables: 10,335 Rust lines for 1,388 Python declaration lines. Hand-written: 2,912 Rust lines, of which 159 are throwaway wiring. The slice follows about 628 Python lines, and the record checks follow more. The Rust does less than the Python, because many methods refuse.

## Differences between Mercury and Hermes

Nothing is filtered. The full list is in [differences.txt](results/differences.txt).

**The plugin with one tool and one guard: 17 of 59 values differ.**

- **Argument validation (14 values).** Hermes checks the final arguments in its guard step, before the tool. Mercury has no such step, so the tool handler refuses the call. The tool does not run in either host. The error text differs: Hermes says `Invalid final tool arguments: ...`, Mercury says `... The tool was NOT invoked.`. For an unknown name, Hermes gives its own sentence and Mercury gives the `tools.py` sentence.
- **A call after unload (3 values).** Hermes answers "Unknown tool". The Mercury host process has ended.

**Found by an independent review, outside these counts.**

- Hermes repairs argument types before the guard. Mercury gives the guard the arguments as they arrive. For `{"value": "-1"}` the Hermes guard blocks the call; in Mercury the guard allows it and the tool handler refuses it, so the tool does not run.
- There is one more point about argument handling in existing Mercury code (not in this branch). We send it to the maintainers privately, as `SECURITY.md` asks.

**The edge cases: 22 of 71 values differ.**

- **A guard that fails (9 values).** Hermes gives a block decision. The Mercury host gives an error, and the engine blocks the call.
- **The event (6 values).** Hermes also sends `api_request_id`, `conversation_id` and `middleware_trace`. Mercury does not send them, so `present` and `empty_ids` differ.
- **Approval (3 values).** Mercury's decision keeps `rule_key`. The engine ignores it.
- **A tool that raises (3 values).** Hermes adds `[TOOL_ERROR] Tool execution failed: <type>:`. Mercury gives the message only.
- **`ctx.session` (1 value).** It refuses in Mercury.

**In an agent turn**, Mercury puts each plugin result in an MCP envelope: `{"content":[{"text":"{\"answer\": 6}",...}],"isError":false}`. Hermes gives the model `{"answer": 6}`. Mercury does this for every Python plugin today. This branch does not change it.

`TestHost` has no loader, does not enforce a guard and cannot cancel a call.

## What is not built

- **`Plugin`:** 33 other declarations, for example commands, providers, memory, middleware and skills. Each one refuses with `SDK part Plugin.<name> is not offered by Mercury`.
- **Hooks:** every hook except `tool.before_call`.
- **Services:** everything except `data_dir`. Settings, secrets, state, model calls and HTTP refuse.
- **Session:** a tool gets the session ID and the task ID. `ctx.session` refuses.
- **Setup:** `spawn` and `on_cleanup` refuse. A cleanup function that `setup` returns works.
- **Memory:** `MemoryProvider` is a base class with the upstream shape. Mercury does not deliver memory from an SDK plugin.
- **Record methods:** 12 are ported. 46 refuse.
- **Modules:** `context`, `terminal`, `testing` and the class `middleware.Next` do not exist. `providers` and `memory` hold `MemoryProvider` only.
- **After unload:** a service object that a plugin kept is not disabled, as it is in Hermes.
- **Error to the user:** when a plugin uses a refused part at load, Mercury's failure note gives the error type only.

Smaller differences in the record classes, all listed in [residuals.txt](results/residuals.txt):

- annotations read as text: 212 of 637 values,
- names in the class dictionary, for example `__firstlineno__`: 174 classes,
- signatures of protocol members: 64 of 64 (Mercury has the names only),
- method docstrings: 48 of 55.

## Commits on the branch

1. **Outside the slice:** `wire.rs:98`, one nested `if` that Clippy reported on the base. The condition is the same. A new test covers it, and that test also passes on the old code. Three broken versions turn it red.
2. The generated tables.
3. The slice, with the naming exceptions.

## Checks on the branch

- Mercury's own standards checks: 11 of 11 pass, with the five naming exceptions. Without any one of them, or with a count raised by one, the naming check fails. No ceiling changed.
- Mutation test on every changed Rust line: 1,589 mutants. 132 were caught and 0 survived. 1,457 did not compile, so they prove nothing.
- All 44 unit tests of the crate pass, and 42 of them are new. 17 removal controls turned their named check red. Two more controls did so in the engine turn: no guard, and no cancellation.
- Mercury's 36 host tests for ordinary `register(ctx)` plugins pass on the default build, and on a lab build with the SDK installed.
- 15 functions in the new files have an advisory complexity finding. None is above Mercury's limit of 25.

## Not for a release

- The code compiles only for tests and with the Cargo feature `sdk-lab`, which is off by default. A default build has no trace of it, and Mercury's 36 host tests pass on it.
- **Throwaway code:** `sdk/lab.rs`, the feature, three marked places in `main.rs`, and the variable `SDK_TOOLS_PATH`. A lab build does nothing with the SDK until that variable names `tools.py`.
- The new unit tests need Python 3.14 and pydantic. With Mercury's Python 3.13.18, 39 of the 44 unit tests fail, so `cargo test --workspace` is red there. The default build and the 36 host tests pass on 3.13.18.
- Windows and macOS: not tested. Speed: not measured on this branch.

## Repeat it

```sh
export MERCURY_SOURCE=<the code branch>  HERMES_SOURCE=<Hermes agent at ce0bcaef>
export PY=<python 3.14>  PYO3_PYTHON=$PY  OUT=<a new folder>
bash repeat.sh
```

Limit: the steps "records", "structure" and "known residual differences" expect exit 1 because docstrings differ, so a new difference of another kind does not change their exit code. Compare their `==` summary lines with `results/`.

The script runs plugin code, so use a container without a network. Each step prints its exit code and the expected one. We ran it once from a fresh clone, and no step had an unexpected result.

| Folder | Content |
|---|---|
| `fixtures/` | The plugin with one tool and one guard, the edge cases, and `packing-list` (unchanged, commit `60c4c20` of https://github.com/Sahil-SS9/hermes-plugin-sdk-builder-and-migration-skill) |
| `compare/` | The probes and comparisons |
| `engine/` | The agent turns and the stand-in model |
| `generator/` | The Rust tools that make the tables, and the snapshot of the upstream declarations |
| `results/` | Output of `repeat.sh` |
| `licences/` | The MIT notices for the upstream text and for `packing-list` |
