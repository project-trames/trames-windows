# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the original SQLite requests before emitting the per-run tables."""

import csv
from statistics import median


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def read(name):
    with open(name, newline="") as f:
        rows = list(csv.reader(f))
    tests = {r[0]: r[1:] for r in rows[1:] if r[0] != "io"}
    events = [r[1:] for r in rows[1:] if r[0] == "io"]
    require(len(tests) + len(events) == len(rows) - 1, name)
    require(all(int(e[5]) == 0 for e in events), name)
    return tests, events


def summarize():
    sql, order = [], []
    reference = None
    extra = None
    for path in ("win", "hosted", "guest"):
        for i in (1, 2, 3):
            for mode in ("base", "ahead"):
                name = f"{path}-{mode}-{i}.csv"
                tests, events = read(name)
                original = [e[:-1] for e in events if e[2] != "A"]
                additions = [e[:-1] for e in events if e[2] == "A"]
                if reference is None:
                    reference = original
                    offsets = [
                        int(e[3])
                        for e in original
                        if e[:3] == ["sql_blob_update", "D", "R"]
                    ]
                    require(offsets == list(range(196608, 6275072, 4096)) * 2, name)
                    wal = [
                        int(e[3])
                        for e in original
                        if e[:3] == ["sql_checkpoint", "L", "R"]
                    ]
                    require(
                        len(wal) == 1487
                        and sum(wal[j] - wal[j - 1] == 4120 for j in range(1, len(wal)))
                        == 1484,
                        name,
                    )
                    require(len(reference) == 10824, name)
                require(original == reference, name)
                require(bool(additions) == (mode == "ahead"), name)
                if additions:
                    extra = extra or additions
                    require(extra == additions and len(extra) == 373, name)
                require(len(tests) == (12 if mode == "base" else 8), name)
                for stage, t in tests.items():
                    if not stage.startswith("sql_"):
                        order.append([path, i, stage, t[0], t[4], t[5], t[6]])
                        continue
                    calls = [e for e in events if e[0] == stage]
                    count = [sum(e[2] == op for e in calls) for op in "RWSTA"]
                    duration = [
                        round(sum(float(e[6]) for e in calls if e[2] == op) / 1000, 6)
                        for op in "RWSTA"
                    ]
                    sizes = [
                        sum(int(e[4]) for e in calls if e[2] == op) for op in "RWA"
                    ]
                    sql.append(
                        [
                            path,
                            mode,
                            i,
                            stage,
                            int(t[0]),
                            round(float(t[2]) * 1000, 6),
                            *count,
                            *sizes,
                            *duration,
                        ]
                    )
    for dest, fields, rows in [
        ("order.csv", "path round test ops mib_s p50_us p95_us", order),
        (
            "sqlite.csv",
            (
                "path mode round test ops total_ms reads writes syncs truncates extra_reads "
                "read_bytes write_bytes extra_bytes read_ms write_ms sync_ms truncate_ms extra_ms"
            ),
            sql,
        ),
    ]:
        with open(dest, "w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow(fields.split())
            writer.writerows(rows)
    print(
        "Identical timed SQLite operations:", len(reference), "Extra reads:", len(extra)
    )
    for path in ("win", "hosted", "guest"):
        for stage in (
            "sql_blob_insert",
            "sql_checkpoint",
            "sql_blob_update",
            "sql_blob_read",
        ):
            for mode in ("base", "ahead"):
                group = [
                    r for r in sql if r[0] == path and r[1] == mode and r[3] == stage
                ]
                print(
                    path,
                    stage,
                    mode,
                    *(
                        round(median(r[j] for r in group), 3)
                        for j in [5, 14, 15, 16, 17, 18]
                    ),
                )
        for stage in ("ascending", "descending", "step2", "ascending_again"):
            group = [r for r in order if r[0] == path and r[2] == stage]
            print(path, stage, median(float(r[4]) for r in group))


if __name__ == "__main__":
    summarize()
