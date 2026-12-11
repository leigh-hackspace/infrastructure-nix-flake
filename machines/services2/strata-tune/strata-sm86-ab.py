#!/usr/bin/env python3
"""One arm of the sm_86 switch A/B on services2 — what `STRATA_ROUTE_PRIOR` and
`STRATA_PROMPT_ATTN_IMMA` actually cost us, on the pack pi answers from.

  sudo env STRATA_BENCH_KEY=... systemd-run --property=Type=simple \
      --setenv=PATH=/run/current-system/sw/bin --setenv=STRATA_BENCH_KEY \
      --unit=strata-sm86-ab python3 machines/services2/strata-tune/strata-sm86-ab.py \
      https://strata-services2.int.leighhack.org route_prior_off
  # then poll:  journalctl -u strata-sm86-ab -b   (AGENTS.md rule 11 — never `sleep`)

**Why this exists.** Upstream's gate for `STRATA_ROUTE_PRIOR` is one discrete NVIDIA
card of <=13 GiB (`kSmallCardGiB = 13.0` in `sm120_series.hpp`), and this box's 12 GB
RTX 3060 is *the* card that gate was written for; upstream measured **+15 % story /
+37 % code** on their own 3060 (`STRATA.md`, "Update: engine 0.1.52"). Nobody has run
either number on the IQ1_M, 256-of-512-expert pack this box serves, and the same
upstream sample says **fewer agent loops finish** at 1.5: 4.5/10 over 4 runs against
5.6/7 with it off. So the claim is *"faster answers, possibly fewer completed loops"*
and neither half is ours — `docs/follow-ups.md` has the open item.

**Why a script and not a verdict.** Neither flag is in a unit yet. `extraEnv` is read
at engine start (`sm120_series.hpp`), so an arm is a switch, not an argument to this
tool: the flip lives in `strata.nix`, and this prints one comparable line per arm.
Run it once per arm and diff the lines. Both arms send a **fixed-seed** prompt, so the
only difference between two lines is the engine's config. `argv[3]` is `max_tokens`
(default 4000): a ceiling below ~2k is swallowed whole by reasoning, and this tool's
first run measured exactly that on `aibox/qwen4-35b-a3b-ultra` — `finish=length`, an
empty `content`, `loops=0`. That is a ceiling artefact, not a loop, and reading it as
either would be a wrong verdict about the model.

**What the line is for, and why speed is not the deciding column.** Three numbers, in
the order the decision turns on them:

- `loops=` — the `hmm` count in the reasoning. This is the disqualifier. A fleet that
  retired a quant tier because it looped (`STRATA.md`, "Amended again the same day")
  does not buy +37 % with turns that never finish, so a faster line with a larger
  `loops=` is a *loss* and `finish=length` says the same thing from the other side.
- `md5=` — `content` and `reasoning` hashed separately, the house rule for comparing
  two arms' outputs without reading them ("keep the two runs' `md5` of the
  completion"). `route_prior` is another summation order, so answers moving at a
  near-tie is expected, not a fault; `STRATA_PROMPT_ATTN_IMMA`'s own note says the
  same. A *large* move is a finding either way.
- `prompt/s` and `decode/s` — the speed claim itself, read from the engine's own
  `timings` rather than from wall clock.

**What it is not.** Not a quality score (`strata-answer-score.py` is the answer-key
gate), not a retrieval check at range (`strata-needle.py`), and not a receipt that a
flag took effect. Only the engine's own start line is that: `journalctl -u strata -n 50`
must show the sm_86 table line, and the arm's name in the output is a label, not a
measurement. `STRATA_DEFAULTS=026` is the one-step rollback for the whole 0.2.7 set.
"""

import hashlib
import json
import os
import sys
import time
import urllib.request

base = (sys.argv[1] if len(sys.argv) > 1 else "https://strata-services2.int.leighhack.org").rstrip("/")
arm = sys.argv[2] if len(sys.argv) > 2 else "unlabelled"
max_tokens = int(sys.argv[3]) if len(sys.argv) > 3 else 4000
key = os.environ.get("STRATA_BENCH_KEY")

# Fixed seed, fixed text: two arms must send byte-identical prompts, so the only
# variable is what the engine resolved at start. One coding task and one explanatory
# one, because upstream's split is +37 % code / +15 % story and averaging the two
# would hide which half moved.
PROMPT = (
    "Write a bash function `wait_for_port` that takes a port number and a timeout in "
    "seconds, polls until something is listening on that TCP port, and returns 0 or 1. "
    "Then explain in two sentences why polling with `nc -z` in a loop is preferable to "
    "a single blocking connect when the service is still starting.\n"
)

payload = {"messages": [{"role": "user", "content": PROMPT}],
           "max_tokens": max_tokens}
headers = {"content-type": "application/json"}
if key:
    headers["authorization"] = "Bearer " + key

t0 = time.time()
try:
    req = urllib.request.Request(base + "/v1/chat/completions",
                                 data=json.dumps(payload).encode(), headers=headers)
    with urllib.request.urlopen(req, timeout=1800) as r:
        d = json.loads(r.read())
    choice = (d.get("choices") or [{}])[0]
    msg = choice.get("message") or {}
    content = (msg.get("content") or "")
    reasoning = (msg.get("reasoning_content") or "")
    t = d.get("timings") or {}

    def md5(s):
        return hashlib.md5(s.encode()).hexdigest()[:12]

    def rate(key_name):
        # The decode rate is `predicted_per_second`, not `decode_per_second` — the
        # engine's own `timings` keys are cache_n, draft_n, draft_n_accepted,
        # predicted_{n,ms,per_second,per_token_ms}, prompt_{n,ms,per_second,
        # per_token_ms} (measured live 2026-12-11). Asking for a key that does not
        # exist prints `-`, which reads as "the engine reported nothing".
        v = t.get(key_name)
        return ("%.1f" % v) if isinstance(v, (int, float)) else "-"

    def rate_any(names):
        for n in names:
            v = t.get(n)
            if isinstance(v, (int, float)):
                return "%.1f" % v
        return "-"

    # draft_n / draft_n_accepted are the drafter's own counters: a non-zero pair is
    # the receipt that MTP is dispatching, which no banner reports.
    print("%-16s finish=%-8s loops=%-4d draft=%s/%s md5=content:%s reasoning:%s  "
          "prompt_n=%s prompt/s=%s decode/s=%s  think=%d" % (
              arm,
              choice.get("finish_reason"),
              reasoning.lower().count("hmm"),
              t.get("draft_n", "-"), t.get("draft_n_accepted", "-"),
              md5(content), md5(reasoning),
              t.get("prompt_n"),
              rate("prompt_per_second"), rate_any(["predicted_per_second", "decode_per_second"]),
              len(reasoning)))
    if not content.strip():
        # The thinking budget ate the turn: an empty `content` is a turn an agent
        # cannot act on, which is the failure mode, whatever the rates say.
        # Measured 2026-12-11 on `aibox/qwen4-35b-a3b-ultra` at max_tokens 600:
        # `finish=length`, `content` md5 d41d8cd98f00 (the empty string),
        # reasoning 2,373 chars, loops=0 -- a ceiling, not a loop.
        print("  WARNING: empty `content` after %d tokens of budget -- this turn "
              "produced nothing to act on (raise argv[3] or raise the engine's "
              "thinking budget; `loops=0` says it is the ceiling, not a loop)" % max_tokens)
        print("  timings keys seen: %s" % ",".join(sorted(t)))
except Exception as e:                                                       # noqa: BLE001
    print("%-16s FAILED after %.0fs: %s" % (arm, time.time() - t0, e))
