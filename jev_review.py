#!/usr/bin/env python3
"""Score a Markdown article with Jev (TypeSafe's System One model), in one call per run.

    jev-review article.md [--runs 3] [--headline "Alt title"]... [--json]
    jev-review --compare draft1.md draft2.md [--runs 3]

Scores are 0..4 from Jev, shown out of 10. Checks are yes/no probabilities, shown as %.
The key comes from JEV_API_KEY in the environment, else from the nearest .env file
(walking up from the current directory). Standard library only.

Exit codes: 0 targets met (with --compare: at least one file meets every target),
1 targets missed, 2 usage or API error.
"""
import argparse
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request

JEV_URL = "https://api.typesafe.ai/v1/systemone"
MODEL = "jev-latest"
MAX_SECTIONS = 12
# USD per million input tokens, as of Dec 2026. Output is free. Check docs.typesafe.ai/models.
PRICE_PER_MTOK = 0.042

SCORES = {
    "headline": ("Headline", "Would someone scrolling a list of articles click on `article.title` (with `article.subtitle`)?", [
        "A vague or generic title that says nothing about the article; most people scroll past",
        "Says the topic but gives no reason to click",
        "Clear topic and a hint of what the reader gets",
        "Specific and intriguing; a curious reader in the topic would click",
        "Hard to scroll past: a concrete promise, a surprise or a story that makes most readers click"]),
    "opening": ("Opening", "Does the first paragraph of OPENING make the reader want to read the second?", [
        "Slow or confusing start: throat-clearing, background or filler before anything happens",
        "Gets to the topic but flatly, with no reason to keep going",
        "A decent start that sets up what the article is about",
        "A strong start: a concrete problem, moment or claim that pulls the reader in",
        "Gripping: the reader is hooked within the first two sentences"]),
    "clarity": ("Clarity", "How easy is `article` to follow for a curious reader who is not a specialist?", [
        "Hard to follow: jargon without explanation, jumps between ideas, unclear point",
        "Followable with effort; several parts need rereading",
        "Mostly clear, with a few dense or unexplained parts",
        "Clear throughout; terms are explained and each part leads to the next",
        "Effortless: plain language, a clear thread and well-chosen examples"]),
    "finish": ("Read to the end", "Would a typical visitor who opened `article` read it to the end?", [
        "Most would leave within the first few paragraphs",
        "Most would skim and leave halfway",
        "About half would finish",
        "Most interested readers would finish",
        "Nearly everyone who starts would finish it"]),
}

CHECKS = {
    "promise": ("Opening says what the reader gets", "Does the first paragraph of OPENING tell the reader what they will get from the article?"),
    "wall": ("Long stretch with no heading, image or code", "Does `article` have a long run of plain paragraphs with no heading, image, list or code block to break it up?"),
    "ending": ("Ends with a clear point or next step", "Does `article` end with a clear takeaway, conclusion or next step for the reader?"),
    "ai": ("Reads as AI-written", 'Does `article` read like AI-generated text: stock phrases, "not X but Y" contrasts, em dashes everywhere, lists of three, inflated claims or one-line dramatic closers?'),
}

SECTION_LEVELS = [
    "Most readers who reach this section would stop here or skip past it",
    "Readers would skim it, looking for something useful",
    "Readers would read parts of it",
    "Readers would read it through",
    "Readers would read it closely; it is a highlight of the article",
]

# Wording of the per-section and alternative-headline questions. SID and HID are replaced
# with the section or headline id (s1, h1, ...).
SECTION_QUESTIONS = {
    "keep": "A reader has read `article` up to the section `article.sections.SID`. Would they keep reading through that section?",
    "wall": "Is `article.sections.SID` a long run of plain paragraphs with no list, image, table or code block to break it up?",
    "clarity": "How easy is `article.sections.SID` to follow for a curious reader who is not a specialist?",
    "headline": "Would someone scrolling a list of articles click on the headline `headlines.HID`, for the article `article`?",
}

# Targets: scores out of 10, checks as % yes. A number means "at least", {"max": n} means "at most".
TARGETS = {"headline": 7, "opening": 7, "clarity": 7, "finish": 7,
           "promise": 70, "wall": {"max": 30}, "ending": 70, "ai": {"max": 60}}


class ReviewError(Exception):
    """Anything that should end the run with exit code 2."""


# ---------------------------------------------------------------- article parsing

def _unquote(v):
    v = v.strip()
    if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"":
        return v[1:-1]
    return v


def _split_inline(s):
    items, cur, quote = [], "", None
    for ch in s:
        if quote:
            if ch == quote:
                quote = None
            else:
                cur += ch
        elif ch in "'\"":
            quote = ch
        elif ch == ",":
            items.append(cur.strip())
            cur = ""
        else:
            cur += ch
    items.append(cur.strip())
    return [i for i in items if i]


def parse_frontmatter(text):
    """Return (meta, body). Handles `key: value`, quoted values, [a, b] and `- item` lists.
    Lines it cannot parse are ignored."""
    text = text.lstrip("﻿")
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return {}, text
    end = next((i for i in range(1, len(lines)) if lines[i].strip() == "---"), None)
    if end is None:
        return {}, text
    meta, block = {}, lines[1:end]
    i = 0
    while i < len(block):
        line = block[i]
        i += 1
        m = re.match(r"^([A-Za-z_][\w-]*)\s*:\s*(.*?)\s*$", line)
        if not m:
            continue
        key, val = m.group(1), m.group(2)
        if val == "":
            items = []
            while i < len(block) and re.match(r"^\s*-(\s|$)", block[i]):
                items.append(_unquote(re.sub(r"^\s*-\s*", "", block[i])))
                i += 1
            meta[key] = [x for x in items if x] if items else ""
        elif val.startswith("[") and val.endswith("]"):
            meta[key] = _split_inline(val[1:-1])
        else:
            meta[key] = _unquote(val)
    return meta, "\n".join(lines[end + 1:])


def _fence_line(line):
    return re.match(r"^\s*(```|~~~)", line) is not None


def pull_heading(body):
    """First `# ` heading outside code fences: return (title, body without that line)."""
    lines, fenced = body.split("\n"), False
    for i, line in enumerate(lines):
        if _fence_line(line):
            fenced = not fenced
        m = None if fenced else re.match(r"^#\s+(.+?)\s*#*\s*$", line)
        if m:
            return m.group(1), "\n".join(lines[:i] + lines[i + 1:])
    return "", body


def _as_text(v):
    return ", ".join(v) if isinstance(v, list) else str(v or "")


def read_article(path, title=None, subtitle=None):
    """Return (title, subtitle, body). Flags win over frontmatter; with no title
    the first `# ` heading becomes the title and leaves the body."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    meta, body = parse_frontmatter(text)
    t = title or _as_text(meta.get("title"))
    if not t:
        t, body = pull_heading(body)
    return t, subtitle if subtitle is not None else _as_text(meta.get("subtitle")), body


def split_sections(body):
    """Text before the first #/##/### heading, and the sections after it (not inside code fences)."""
    intro, sections, current, fenced = [], [], None, False
    for line in body.split("\n"):
        if _fence_line(line):
            fenced = not fenced
        h = None if fenced else re.match(r"^#{1,3}\s+(.+?)\s*#*\s*$", line)
        if h and len(sections) < MAX_SECTIONS:
            current = {"heading": h.group(1), "text": []}
            sections.append(current)
        else:
            (current["text"] if current else intro).append(line)
    return "\n".join(intro).strip(), [{"heading": s["heading"], "text": "\n".join(s["text"]).strip()} for s in sections]


# ---------------------------------------------------------------- key and config

def _env_file_key(path):
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if line.startswith("export "):
                    line = line[7:]
                k, _, v = line.partition("=")
                if k.strip() == "JEV_API_KEY":
                    v = _unquote(v)
                    if v:
                        return v
    except OSError:
        pass
    return None


def find_api_key(start=None):
    """JEV_API_KEY from the environment, else from the nearest .env (walking up) that has it."""
    key = os.environ.get("JEV_API_KEY")
    if key:
        return key
    d = os.path.abspath(start or os.getcwd())
    while True:
        env = os.path.join(d, ".env")
        if os.path.isfile(env):
            key = _env_file_key(env)
            if key:
                return key
        parent = os.path.dirname(d)
        if parent == d:
            break
        d = parent
    raise ReviewError("No JEV_API_KEY: set it in the environment or put JEV_API_KEY=... in a .env file")


def _is_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def _check_target(k, v):
    if _is_number(v):
        return v
    if isinstance(v, dict) and set(v) == {"max"} and _is_number(v["max"]):
        return v
    raise ReviewError(f'config: target "{k}" must be a number or {{"max": number}}')


def apply_config(cfg, scores=None, checks=None, targets=None):
    """Return (scores, checks, targets) with the config merged over the built-ins (copies)."""
    scores, checks, targets = dict(scores or SCORES), dict(checks or CHECKS), dict(targets or TARGETS)
    if not isinstance(cfg, dict):
        raise ReviewError("config: top level must be a JSON object")
    for k, v in (cfg.get("scores") or {}).items():
        if isinstance(v, dict):
            v = [v.get("label"), v.get("instructions"), v.get("criteria")]
        if (not isinstance(v, list) or len(v) != 3 or not isinstance(v[0], str) or not isinstance(v[1], str)
                or not isinstance(v[2], list) or len(v[2]) < 2 or not all(isinstance(c, str) for c in v[2])):
            raise ReviewError(f'config: score "{k}" needs label, instructions and at least two criteria')
        scores[k] = (v[0], v[1], v[2])
    for k, v in (cfg.get("checks") or {}).items():
        if isinstance(v, dict):
            v = [v.get("label"), v.get("instructions")]
        if not isinstance(v, list) or len(v) != 2 or not all(isinstance(x, str) for x in v):
            raise ReviewError(f'config: check "{k}" needs label and instructions')
        checks[k] = (v[0], v[1])
    for k, v in (cfg.get("targets") or {}).items():
        if v is None:
            targets.pop(k, None)
        else:
            targets[k] = _check_target(k, v)
    for k in targets:
        if k not in scores and k not in checks:
            raise ReviewError(f'config: target "{k}" matches no score or check')
    return scores, checks, targets


def load_config(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError) as e:
        raise ReviewError(f"config {path}: {e}")


# ---------------------------------------------------------------- the call

def post_jev(api_key, payload, timeout=60):
    """POST to Jev, one retry on 429/529. Returns the parsed JSON response."""
    body = json.dumps(payload).encode()
    for attempt in range(2):
        req = urllib.request.Request(JEV_URL, data=body, method="POST", headers={
            "Authorization": f"Bearer {api_key}", "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as res:
                return json.load(res)
        except urllib.error.HTTPError as e:
            if e.code in (429, 529) and attempt == 0:
                try:
                    wait = float(e.headers.get("retry-after") or 0.5)
                except ValueError:
                    wait = 0.5
                time.sleep(min(wait, 2))
                continue
            raise ReviewError(f"Jev returned {e.code}: {e.read().decode(errors='replace')[:300]}")
        except (urllib.error.URLError, OSError, ValueError) as e:
            raise ReviewError(f"Jev request failed: {e}")


def build_questions(title, deck, body, headlines, scores=None, checks=None):
    scores, checks = scores or SCORES, checks or CHECKS
    intro, sections = split_sections(body)
    sids = [f"s{i + 1}" for i in range(len(sections))]
    hids = [f"h{i + 1}" for i in range(len(headlines))]
    state = {"article": {"title": title, "subtitle": deck, "intro": intro,
                         "sections": dict(zip(sids, sections))}}
    if headlines:
        state["headlines"] = dict(zip(hids, headlines))
    opening = "`article.intro`" if intro or not sections else "`article.sections.s1.text`"

    q = {}
    for k, (_, ins, crit) in scores.items():
        q[k] = {"type": "score", "instructions": ins.replace("OPENING", opening), "criteria": crit}
    for k, (_, ins) in checks.items():
        q[k] = {"type": "noul", "instructions": ins.replace("OPENING", opening)}
    clarity = (scores.get("clarity") or SCORES["clarity"])[2]
    for sid in sids:
        q[f"section_{sid}"] = {"type": "score", "criteria": SECTION_LEVELS,
                               "instructions": SECTION_QUESTIONS["keep"].replace("SID", sid)}
        q[f"sectionwall_{sid}"] = {"type": "noul", "instructions": SECTION_QUESTIONS["wall"].replace("SID", sid)}
        q[f"sectionclarity_{sid}"] = {"type": "score", "criteria": clarity,
                                      "instructions": SECTION_QUESTIONS["clarity"].replace("SID", sid)}
    headline_crit = (scores.get("headline") or SCORES["headline"])[2]
    for hid in hids:
        q[f"headline_{hid}"] = {"type": "score", "criteria": headline_crit,
                                "instructions": SECTION_QUESTIONS["headline"].replace("HID", hid)}
    return state, q, sections, sids, hids


def _to_ten(raw, n_levels):
    return round(raw / (n_levels - 1) * 10, 1)


def parse_run(res, questions, scores, checks, sections, sids, headlines, hids):
    """One response -> {tokens, model, scores (/10), checks (%), sections, headlines}."""
    try:
        a = res["answers"]
    except (KeyError, TypeError):
        raise ReviewError("Jev response has no answers")

    def get(k, field):
        try:
            return float(a[k][field])
        except (KeyError, TypeError, ValueError):
            raise ReviewError(f'Jev response is missing {field} for "{k}"')

    run = {"model": res.get("model"), "inputTokens": (res.get("usage") or {}).get("input_tokens"),
           "scores": {}, "checks": {}, "sections": [], "headlines": []}
    for k, (_, _, crit) in scores.items():
        run["scores"][k] = _to_ten(get(k, "score"), len(crit))
    for k in checks:
        run["checks"][k] = round(get(k, "noul") * 100)
    for s, sid in zip(sections, sids):
        run["sections"].append({
            "heading": s["heading"],
            "keep": _to_ten(get(f"section_{sid}", "score"), len(SECTION_LEVELS)),
            "clarity": _to_ten(get(f"sectionclarity_{sid}", "score"), len(questions[f"sectionclarity_{sid}"]["criteria"])),
            "wall": round(get(f"sectionwall_{sid}", "noul") * 100)})
    for h, hid in zip(headlines, hids):
        run["headlines"].append({"text": h, "score": _to_ten(get(f"headline_{hid}", "score"), len(questions[f"headline_{hid}"]["criteria"]))})
    return run


def stat(values, pct=False):
    mean = sum(values) / len(values)
    return {"mean": round(mean) if pct else round(mean, 1),
            "min": min(values), "max": max(values)}


def aggregate(runs, scores=None, checks=None):
    """Combine run dicts into mean/min/max per metric."""
    scores, checks = scores or SCORES, checks or CHECKS
    metrics = {}
    for k, (label, _, crit) in scores.items():
        m = stat([r["scores"][k] for r in runs])
        idx = min(max(round(m["mean"] / 10 * (len(crit) - 1)), 0), len(crit) - 1)
        metrics[k] = {"label": label, "kind": "score", "level": crit[idx], **m}
    for k, (label, _) in checks.items():
        metrics[k] = {"label": label, "kind": "check", **stat([r["checks"][k] for r in runs], pct=True)}
    sections = []
    for i, s in enumerate(runs[0]["sections"]):
        sections.append({"heading": s["heading"],
                         "keep": stat([r["sections"][i]["keep"] for r in runs]),
                         "clarity": stat([r["sections"][i]["clarity"] for r in runs]),
                         "wall": stat([r["sections"][i]["wall"] for r in runs], pct=True)})
    headlines = [{"text": h["text"], **stat([r["headlines"][i]["score"] for r in runs])}
                 for i, h in enumerate(runs[0]["headlines"])]
    return {"model": runs[0].get("model"), "runs": len(runs),
            "inputTokens": [r.get("inputTokens") for r in runs],
            "metrics": metrics, "sections": sections, "headlines": headlines}


def review(title, deck, body, headlines, api_key, runs=1, scores=None, checks=None):
    scores, checks = scores or SCORES, checks or CHECKS
    state, questions, sections, sids, hids = build_questions(title, deck, body, headlines, scores, checks)
    payload = {"model": MODEL, "state": state, "questions": questions}
    parsed = []
    for i in range(runs):
        if runs > 1:
            print(f"jev-review: run {i + 1}/{runs}", file=sys.stderr)
        parsed.append(parse_run(post_jev(api_key, payload), questions, scores, checks, sections, sids, headlines, hids))
    return aggregate(parsed, scores, checks)


# ---------------------------------------------------------------- targets

def judge(m, target):
    """(ok, borderline) for one aggregated metric. Borderline: runs disagree and the target is inside the spread."""
    if isinstance(target, dict):
        ok = m["mean"] <= target["max"]
    else:
        ok = m["mean"] >= target
    lim = target["max"] if isinstance(target, dict) else target
    return ok, m["min"] < m["max"] and m["min"] <= lim <= m["max"]


def target_text(target):
    return f"<= {target['max']}" if isinstance(target, dict) else f">= {target}"


def judge_all(metrics, targets):
    return {k: dict(zip(("ok", "borderline"), judge(metrics[k], t)), target=t)
            for k, t in (targets or {}).items() if k in metrics}


def check_targets(result, targets):
    """List of miss strings, e.g. 'Opening: 6.4 (target >= 7)'; ' (borderline)' is added when it could go either way."""
    misses = []
    for k, j in judge_all(result["metrics"], targets).items():
        if not j["ok"]:
            m = result["metrics"][k]
            misses.append(f"{m['label']}: {m['mean']} (target {target_text(j['target'])})"
                          + (" (borderline)" if j["borderline"] else ""))
    return misses


# ---------------------------------------------------------------- output

def fmt_stat(m, spread, short=False):
    if m["kind"] == "score":
        s = f"{m['mean']:.1f}" + ("" if short else "/10")
        sp = f" ({m['min']:.1f}-{m['max']:.1f})"
    else:
        s = f"{m['mean']:.0f}%" + ("" if short else " yes")
        sp = f" ({m['min']:.0f}-{m['max']:.0f})"
    return s + (sp if spread else "")


def cost_line(tokens, price):
    return (f"input tokens {tokens:,} · about ${tokens * price / 1e6:.4f} "
            f"at ${price:g} per million input tokens (output is free)")


def cost_lines(result, price):
    toks = [t for t in result["inputTokens"] if isinstance(t, (int, float))]
    if not toks:
        return []
    if len(toks) == 1:
        return [cost_line(toks[0], price)]
    return [f"run {i + 1}: {cost_line(t, price)}" for i, t in enumerate(toks)] + [f"total: {cost_line(sum(toks), price)}"]


def format_report(result, targets, price):
    n = result["runs"]
    judged = judge_all(result["metrics"], targets)
    lines = []
    if n > 1:
        lines.append(f"{n} runs: mean (min-max)")
    for k, m in result["metrics"].items():
        j, mark = judged.get(k), ""
        if j:
            mark = "ok" if j["ok"] else f"MISS (target {target_text(j['target'])})"
            if j["borderline"]:
                mark += " borderline"
        line = f"{m['label']:<45} {fmt_stat(m, n > 1):<24} {mark}"
        lines.append((line.rstrip() + (f"  {m['level']}" if m["kind"] == "score" else "")).rstrip())
    if result["sections"]:
        lines.append("\nSections (would keep reading /10, clarity /10, wall % yes):")
        for s in result["sections"]:
            lines.append(f"  keep {s['keep']['mean']:>4.1f}  clarity {s['clarity']['mean']:>4.1f}  "
                         f"wall {s['wall']['mean']:>3.0f}%  {s['heading']}")
    for h in result["headlines"]:
        lines.append(f"  headline {h['mean']:>5.1f}  {h['text']}")
    if targets is not None:
        misses = check_targets(result, targets)
        lines.append("\nTARGETS MET" if not misses else "\nMISSED:\n  " + "\n  ".join(misses))
        border = [result["metrics"][k]["label"] for k, j in judged.items() if j["borderline"]]
        if border:
            lines.append("Borderline (target inside the min-max range): " + ", ".join(border))
    cl = cost_lines(result, price)
    if cl:
        lines.append("")
        lines.extend(cl)
    return "\n".join(lines)


def format_compare(names, results, targets, price):
    cols = [{k: j for k, j in judge_all(r["metrics"], targets).items()} for r in results]
    runs = max(r["runs"] for r in results)
    header = ["Metric"] + names + (["Target"] if targets is not None else [])
    rows = []
    for k, m in results[0]["metrics"].items():
        row = [m["label"]]
        for r, judged in zip(results, cols):
            cell = fmt_stat(r["metrics"][k], r["runs"] > 1, short=True)
            j = judged.get(k)
            if j:
                cell += " " + ("ok" if j["ok"] else "MISS") + ("~" if j["borderline"] else "")
            row.append(cell)
        if targets is not None:
            row.append(target_text(targets[k]) if k in targets else "-")
        rows.append(row)
    if targets is not None:
        passed = [not check_targets(r, targets) for r in results]
        rows.append(["All targets"] + ["PASS" if p else "MISS" for p in passed] + [""])
    widths = [max(len(r[i]) for r in [header] + rows) for i in range(len(header))]
    fmt = lambda r: "  ".join(c.ljust(w) for c, w in zip(r, widths)).rstrip()
    out = [fmt(header), fmt(["-" * w for w in widths])] + [fmt(r) for r in rows]
    if runs > 1:
        out.append("\nValues are the mean over runs, with (min-max). ~ marks a target inside that range.")
    for name, r in zip(names, results):
        for line in cost_lines(r, price):
            out.append(f"{name}: {line}")
    return "\n".join(out)


def write_log(path, label, text):
    with open(path, "a", encoding="utf-8") as f:
        f.write(f"## {label}\n```text\n{text}\n```\n\n")


def result_json(result, targets, price, path=None):
    judged = judge_all(result["metrics"], targets) if targets is not None else {}
    toks = [t for t in result["inputTokens"] if isinstance(t, (int, float))]
    out = {"model": result["model"], "runs": result["runs"], "metrics": result["metrics"],
           "sections": result["sections"], "headlines": result["headlines"],
           "misses": check_targets(result, targets) if targets is not None else [],
           "borderline": [k for k, j in judged.items() if j["borderline"]],
           "cost": {"inputTokens": result["inputTokens"], "totalInputTokens": sum(toks),
                    "pricePerMillion": price, "usd": round(sum(toks) * price / 1e6, 6)}}
    if path:
        out = {"file": path, **out}
    return out


# ---------------------------------------------------------------- CLI

def build_parser():
    p = argparse.ArgumentParser(prog="jev-review", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("file", nargs="?", help="Markdown article (frontmatter title/subtitle is read)")
    p.add_argument("--compare", nargs="+", metavar="FILE", help="score several files and print one table")
    p.add_argument("--runs", type=int, default=1, help="calls per file; report mean and min-max (default 1)")
    p.add_argument("--headline", action="append", default=[], help="alternative headline to score (up to 5)")
    p.add_argument("--title", help="override the title")
    p.add_argument("--subtitle", help="override the subtitle")
    p.add_argument("--config", metavar="FILE.json", help="JSON with targets, scores, checks to override or add")
    p.add_argument("--no-targets", action="store_true", help="print scores only, no pass/miss; exit 0")
    p.add_argument("--price", type=float, default=PRICE_PER_MTOK, help=f"USD per million input tokens (default {PRICE_PER_MTOK})")
    p.add_argument("--log", metavar="FILE", help="append the text output to FILE as a Markdown block")
    p.add_argument("--label", help="heading for the --log block (default: the file name)")
    p.add_argument("--json", action="store_true", help="print JSON instead of text")
    return p


def run(args):
    if bool(args.file) == bool(args.compare):
        raise ReviewError("give one file, or --compare with several files")
    if args.runs < 1:
        raise ReviewError("--runs must be 1 or more")
    if args.compare and (args.headline or args.title or args.subtitle):
        raise ReviewError("--headline, --title and --subtitle work with a single file, not --compare")
    scores, checks, targets = dict(SCORES), dict(CHECKS), dict(TARGETS)
    if args.config:
        scores, checks, targets = apply_config(load_config(args.config), scores, checks, targets)
    if args.no_targets:
        targets = None
    files = args.compare or [args.file]
    try:
        articles = [read_article(f, args.title, args.subtitle) for f in files]
    except OSError as e:
        raise ReviewError(str(e))
    key = find_api_key()
    results = [review(t, d, b, args.headline[:5], key, args.runs, scores, checks) for t, d, b in articles]

    names = [os.path.basename(f) for f in files]
    if len(set(names)) < len(names):
        names = list(files)
    if args.compare:
        text = format_compare(names, results, targets, args.price)
        data = {"files": [result_json(r, targets, args.price, f) for r, f in zip(results, files)]}
        failed = [bool(check_targets(r, targets)) for r in results] if targets is not None else [False]
        code = 0 if not all(failed) else 1
        data["passed"] = [not x for x in failed] if targets is not None else None
    else:
        text = format_report(results[0], targets, args.price)
        data = result_json(results[0], targets, args.price)
        code = 1 if targets is not None and check_targets(results[0], targets) else 0
    print(json.dumps(data, indent=2) if args.json else text)
    if args.log:
        write_log(args.log, args.label or ("compare: " + ", ".join(names) if args.compare else names[0]), text)
    return code


def main(argv=None):
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    args = build_parser().parse_args(argv)
    try:
        return run(args)
    except ReviewError as e:
        print(f"jev-review: {e}", file=sys.stderr)
        return 2
    except OSError as e:
        print(f"jev-review: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
