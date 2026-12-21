"""Alternating, isolated first-process runs for the two first-screen probes."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import time

from smoke import USER32, matching_window, records


def percentile(values, fraction):
    ordered = sorted(values)
    return round(ordered[math.ceil(len(ordered) * fraction) - 1], 1)


def one(engine, command, log, environment):
    start = time.perf_counter()
    process = subprocess.Popen(list(map(os.fspath, command)), env=environment)
    try:
        while time.perf_counter() - start < 45:
            if log.exists():
                if engine == "native":
                    by_stage = {event["stage"]: event["elapsed_ms"] for event in records(log)}
                    # First paint can precede the input loop while the frame is held.
                    if {"preview_first_draw", "input_message_loop_ready", "editor_document_applied"} <= by_stage.keys():
                        preview = by_stage["preview_first_draw"]
                        ready = max(by_stage["input_message_loop_ready"], by_stage["editor_document_applied"])
                        break
                else:
                    try:
                        result = json.loads(log.read_text(encoding="utf-8"))
                    except json.JSONDecodeError:
                        continue
                    preview = result["preview_content_confirmed"]
                    ready = max(result["input_message_loop_ready"], result["editor_document_applied"])
                    break
            if process.poll() is not None:
                raise RuntimeError(f"{engine} exited {process.returncode}")
            error_log = log.with_name("baseline-error.txt")
            if error_log.exists():
                raise RuntimeError(error_log.read_text(encoding="utf-8"))
            time.sleep(0.010)
        else:
            raise TimeoutError(f"{engine} did not publish readiness")
        return {
            "engine": engine,
            "entry_to_input_ready_ms": round(ready, 1),
            "entry_to_preview_milestone_ms": round(preview, 1),
            "launch_to_external_observation_ms": round((time.perf_counter() - start) * 1000, 1),
        }
    finally:
        if engine == "native":
            handle = matching_window(process.pid, "WimdNativeProbe")
            if handle:
                USER32.PostMessageW(handle, 0x0010, 0, 0)
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser()
    for field in ("native", "wpf", "xaml", "fixture", "output"):
        parser.add_argument(field, type=Path)
    parser.add_argument("--pairs", type=int, default=6)
    args = parser.parse_args()
    native, wpf, xaml, fixture, out = (getattr(args, value).resolve() for value in
                                        ("native", "wpf", "xaml", "fixture", "output"))
    out.mkdir(parents=True, exist_ok=False)
    large = out / "large.md"
    source = fixture.read_text(encoding="utf-8")
    large.write_text(source + "".join(
        f"\n## 合成章节 {index:04d}\n\n这是验证长文档首屏布局的文本。English words and 中文标点，重复段落。\n"
        for index in range(3000)
    ), encoding="utf-8")
    environment = dict(os.environ, WIMD_PROBE_HOLD_MS="200")
    samples = []
    for case, document in (("short", fixture), ("large", large)):
        source_hash = hashlib.sha256(document.read_bytes()).hexdigest()
        for index in range(args.pairs):
            order = ("wpf", "native") if index % 2 == 0 else ("native", "wpf")
            for engine in order:
                directory = out / f"{case}-{index + 1:02d}-{engine}"
                directory.mkdir()
                log = directory / ("native.jsonl" if engine == "native" else "baseline.json")
                command = [native, document, "--log", log, "--state-dir", directory / "state"] if engine == "native" else [wpf, document, xaml, directory]
                entry = one(engine, command, log, environment)
                entry.update(case=case, pair=index + 1, fixture_bytes=document.stat().st_size, fixture_sha256=source_hash)
                samples.append(entry)
                with (out / "samples.jsonl").open("a", encoding="utf-8") as data:
                    data.write(json.dumps(entry) + "\n")
                print(json.dumps(entry), flush=True)
        assert hashlib.sha256(document.read_bytes()).hexdigest() == source_hash
    summary = {}
    for case in ("short", "large"):
        summary[case] = {}
        for engine in ("wpf", "native"):
            rows = [row for row in samples if row["case"] == case and row["engine"] == engine]
            summary[case][engine] = {"count": len(rows)}
            for field in ("entry_to_input_ready_ms", "entry_to_preview_milestone_ms", "launch_to_external_observation_ms"):
                values = [row[field] for row in rows]
                summary[case][engine][field] = {
                    "median": round(statistics.median(values), 1),
                    "range": [min(values), max(values)],
                    "p95_nearest_rank": percentile(values, 0.95),
                }
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
