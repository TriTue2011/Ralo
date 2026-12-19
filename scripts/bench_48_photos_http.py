#!/usr/bin/env python3
"""Benchmark 48 photo HTTP requests (TTFB, total latency, 304) and parse timing logs."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import re
import statistics
import sys
import time
from urllib.parse import urlencode, urlsplit

COMPONENT_STEPS = (
    "auth_ms",
    "alias_ms",
    "lookup_ms",
    "hydrate_ms",
    "open_ms",
    "head_ms",
    "thumb_ms",
    "send_ms",
)
ALL_STEPS = COMPONENT_STEPS + ("total_ms",)

_TIMING_LINE_RE = re.compile(
    r"\[file_view_timing\].*?"
    r"\bsource=(?P<source>\S+)"
    r"\s+status=(?P<status>\d+)"
    r"\s+bytes=(?P<bytes>\d+)"
    r"\s+auth_ms=(?P<auth_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+alias_ms=(?P<alias_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+lookup_ms=(?P<lookup_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+hydrate_ms=(?P<hydrate_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+open_ms=(?P<open_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+head_ms=(?P<head_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+thumb_ms=(?P<thumb_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+send_ms=(?P<send_ms>[0-9]+(?:\.[0-9]+)?)"
    r"\s+total_ms=(?P<total_ms>[0-9]+(?:\.[0-9]+)?)"
)


def _join_request_path(base_path, path):
    prefix = base_path.rstrip("/")
    if not prefix:
        return path
    if not path.startswith("/"):
        return prefix + "/" + path
    return prefix + path


def measure_one(base_url, path, cookie="", if_none_match=None, timeout=30.0):
    """Send one GET request and measure TTFB (first body byte) and total time in ms."""
    parts = urlsplit(base_url)
    scheme = parts.scheme.lower()
    if scheme == "https":
        port = parts.port or 443
        conn = http.client.HTTPSConnection(parts.hostname, port, timeout=timeout)
    elif scheme == "http":
        port = parts.port or 80
        conn = http.client.HTTPConnection(parts.hostname, port, timeout=timeout)
    else:
        raise ValueError(f"Unsupported URL scheme: {parts.scheme!r}")

    headers = {}
    if cookie:
        headers["Cookie"] = cookie
    if if_none_match:
        headers["If-None-Match"] = if_none_match

    req_path = _join_request_path(parts.path, path)

    try:
        t0 = time.perf_counter()
        conn.request("GET", req_path, headers=headers)
        resp = conn.getresponse()
        first = resp.read(1)
        ttfb_ms = (time.perf_counter() - t0) * 1000.0
        rest = resp.read()
        total_ms = (time.perf_counter() - t0) * 1000.0
        body_bytes = len(first) + len(rest)
        return {
            "status": resp.status,
            "bytes": body_bytes,
            "ttfb_ms": ttfb_ms,
            "total_ms": total_ms,
            "etag": resp.getheader("ETag"),
            "vary": resp.getheader("Vary"),
            "cache_control": resp.getheader("Cache-Control"),
            "content_type": resp.getheader("Content-Type"),
        }
    finally:
        conn.close()


def percentile_ms(samples, pct):
    """Return percentile value from samples using round((len - 1) * pct)."""
    if not samples:
        return 0.0
    ordered = sorted(samples)
    idx = int(round((len(ordered) - 1) * pct))
    idx = max(0, min(len(ordered) - 1, idx))
    return float(ordered[idx])


def _avg_ms(samples):
    return float(statistics.fmean(samples)) if samples else 0.0


def run_batch(base_url, paths, cookie="", concurrency=20, etags=None, timeout=30.0):
    """Fetch paths concurrently and aggregate latency, byte, status, and ETag stats."""
    workers = max(1, int(concurrency))
    etag_map = etags or {}

    def _fetch(path):
        return path, measure_one(
            base_url,
            path,
            cookie=cookie,
            if_none_match=etag_map.get(path),
            timeout=timeout,
        )

    t0 = time.perf_counter()
    if paths:
        with ThreadPoolExecutor(max_workers=workers) as executor:
            results = list(executor.map(_fetch, paths))
    else:
        results = []
    wall_ms = (time.perf_counter() - t0) * 1000.0

    ttfb_samples = []
    total_samples = []
    statuses = {}
    out_etags = {}
    total_bytes = 0

    for path, item in results:
        ttfb_samples.append(item["ttfb_ms"])
        total_samples.append(item["total_ms"])
        total_bytes += item["bytes"]
        status_key = str(item["status"])
        statuses[status_key] = statuses.get(status_key, 0) + 1
        if item["etag"]:
            out_etags[path] = item["etag"]

    return {
        "wall_ms": wall_ms,
        "count": len(results),
        "concurrency": workers,
        "total_bytes": total_bytes,
        "ttfb_avg_ms": _avg_ms(ttfb_samples),
        "ttfb_p50_ms": percentile_ms(ttfb_samples, 0.50),
        "ttfb_p95_ms": percentile_ms(ttfb_samples, 0.95),
        "total_avg_ms": _avg_ms(total_samples),
        "total_p50_ms": percentile_ms(total_samples, 0.50),
        "total_p95_ms": percentile_ms(total_samples, 0.95),
        "statuses": statuses,
        "etags": out_etags,
    }


def parse_timing_log(text):
    """Parse [file_view_timing] lines and identify the slowest component step."""
    sources = {}
    step_samples = {name: [] for name in ALL_STEPS}
    count = 0

    for line in text.splitlines():
        match = _TIMING_LINE_RE.search(line)
        if not match:
            continue
        count += 1
        source = match.group("source")
        sources[source] = sources.get(source, 0) + 1
        for step in ALL_STEPS:
            step_samples[step].append(float(match.group(step)))

    steps = {}
    for step in ALL_STEPS:
        vals = step_samples[step]
        steps[step] = {
            "avg_ms": _avg_ms(vals),
            "p50_ms": percentile_ms(vals, 0.50),
            "p95_ms": percentile_ms(vals, 0.95),
            "max_ms": max(vals) if vals else 0.0,
        }

    bottleneck_step = None
    if count > 0:
        bottleneck_step = max(COMPONENT_STEPS, key=lambda name: steps[name]["avg_ms"])

    return {
        "count": count,
        "sources": sources,
        "steps": steps,
        "bottleneck_step": bottleneck_step,
    }


def build_photo_paths(thread_type, thread_id, account="", count=48, prefix="p-", thumb=1):
    """Build URL-encoded /api/file/view paths for a batch of photo messages."""
    paths = []
    for i in range(1, count + 1):
        params = [
            ("thread_type", thread_type),
            ("thread_id", thread_id),
            ("msg_id", f"{prefix}{i:02d}"),
        ]
        if int(thumb) == 1:
            params.append(("thumb", "1"))
        if account:
            params.append(("account", account))
        paths.append("/api/file/view?" + urlencode(params))
    return paths


def _dump_json(payload, compact):
    if compact:
        return json.dumps(payload, separators=(",", ":"), sort_keys=False)
    return json.dumps(payload, indent=2, sort_keys=False)


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Benchmark HTTP latency for 48 photos or parse [file_view_timing] logs."
    )
    parser.add_argument("--base-url", default="", help="Base server URL (e.g. http://127.0.0.1:8080)")
    parser.add_argument("--cookie", default="", help="Cookie header value")
    parser.add_argument("--thread-type", default="group", help="Thread type query parameter")
    parser.add_argument("--thread-id", default="", help="Thread ID query parameter")
    parser.add_argument("--account", default="", help="Optional account query parameter")
    parser.add_argument("--count", type=int, default=48, help="Number of photo requests")
    parser.add_argument("--prefix", default="p-", help="Message ID prefix")
    parser.add_argument("--thumb", type=int, choices=[0, 1], default=1, help="Include thumb=1 when 1")
    parser.add_argument("--concurrency", type=int, default=20, help="Worker count for parallel fetches")
    parser.add_argument("--sequential", action="store_true", help="Force concurrency=1")
    parser.add_argument(
        "--conditional-304",
        action="store_true",
        help="Run a second pass sending If-None-Match from the first pass",
    )
    parser.add_argument("--label", default="", help="Optional label attached to JSON output")
    parser.add_argument("--timeout", type=float, default=30.0, help="Per-request timeout in seconds")
    parser.add_argument(
        "--parse-timing-log",
        default="",
        help="Read [file_view_timing] log from path (or '-' for stdin) and print JSON summary",
    )
    parser.add_argument("--json", action="store_true", help="Print compact single-line JSON")
    args = parser.parse_args(argv)

    if args.parse_timing_log:
        if args.parse_timing_log == "-":
            log_text = sys.stdin.read()
        else:
            with open(args.parse_timing_log, "r", encoding="utf-8", errors="replace") as fh:
                log_text = fh.read()
        summary = parse_timing_log(log_text)
        if args.label:
            summary["label"] = args.label
        print(_dump_json(summary, args.json))
        return 0

    if not args.base_url:
        parser.error("--base-url is required unless --parse-timing-log is given")
    if not args.thread_id:
        parser.error("--thread-id is required unless --parse-timing-log is given")

    concurrency = 1 if args.sequential else max(1, args.concurrency)
    paths = build_photo_paths(
        thread_type=args.thread_type,
        thread_id=args.thread_id,
        account=args.account,
        count=args.count,
        prefix=args.prefix,
        thumb=args.thumb,
    )

    first_pass = run_batch(
        args.base_url,
        paths,
        cookie=args.cookie,
        concurrency=concurrency,
        timeout=args.timeout,
    )
    output = {
        "label": args.label,
        "thread_type": args.thread_type,
        "thread_id": args.thread_id,
        "account": args.account,
        "thumb": args.thumb,
        "count": args.count,
        "concurrency": concurrency,
        "first_pass": {k: v for k, v in first_pass.items() if k != "etags"},
    }
    output["first_pass"]["etag_count"] = len(first_pass["etags"])

    if args.conditional_304:
        second_pass = run_batch(
            args.base_url,
            paths,
            cookie=args.cookie,
            concurrency=concurrency,
            etags=first_pass["etags"],
            timeout=args.timeout,
        )
        output["conditional_304_pass"] = {k: v for k, v in second_pass.items() if k != "etags"}
        output["conditional_304_pass"]["etag_count"] = len(second_pass["etags"])

    print(_dump_json(output, args.json))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
