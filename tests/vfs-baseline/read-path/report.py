# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate a paired guest comparison. Input names are RUN/guest-{bench,bench_edge,flow_third}1.csv."""
import csv
import math
from pathlib import Path
import statistics
import sys


def check(cond, context):
    if not cond:
        raise ValueError(context)


def read(folder):
    metrics = {}
    for name, count in [('bench', 42), ('bench_edge', 5), ('flow_third', 23)]:
        path = folder / ('guest-' + name + '1.csv')
        log = path.with_suffix('.log').read_text()
        check('verified' in log and 'failed' not in log, path)
        with path.open(newline='') as f:
            rows = list(csv.DictReader(f))
        check(len(rows) == count, path)
        for row in rows:
            k = row['test']
            check(k not in metrics, k)
            for key in ('seconds', 'mib_s', 'p95_us'):
                x = float(row[key])
                check(math.isfinite(x) and x >= 0, k)
            check(float(row['seconds']) > 0 and int(row['ops']) > 0, k)
            metrics[k] = row
    return metrics


def collect(prefix, a, b, dest):
    out = []
    for i in range(1, 6):
        first, second = [read(Path(f'{prefix}{i}{v}')) for v in (a, b)]
        check(first.keys() == second.keys(), i)
        for k in first:
            x, y = first[k], second[k]
            check((x['ops'], x['bytes']) == (y['ops'], y['bytes']), k)
            out.append([k, i, x['ops'], x['bytes'], x['seconds'], y['seconds'],
                        x['p95_us'], y['p95_us']])
    with open(dest, 'w', newline='') as f:
        w = csv.writer(f, lineterminator='\n')
        w.writerow(['test', 'pair', 'ops', 'bytes', 'before_s', 'after_s',
                    'before_p95_us', 'after_p95_us'])
        w.writerows(out)


def report(path):
    tests = {}
    with open(path, newline='') as f:
        for row in csv.DictReader(f):
            tests.setdefault(row['test'], []).append(row)
    check(len(tests) == 70, 'expected 70 workloads')
    print('workload                unit     before       after  time_ratio p95_ratio')
    for name, rows in tests.items():
        check([int(row['pair']) for row in rows] == list(range(1, 6)), name)
        size = int(rows[0]['bytes'])
        ops = int(rows[0]['ops'])
        bandwidth = size != 0 and not name.startswith('sql_')
        def value(seconds):
            return size * ops / 2**20 / seconds if bandwidth else 1000 * seconds / ops
        medians = [statistics.median(value(float(row[k])) for row in rows)
                   for k in ['before_s', 'after_s']]
        ratio = statistics.median(float(row['after_s']) / float(row['before_s']) for row in rows)
        tail = '   -'
        if ops > 1 and all(float(r['before_p95_us']) > 0 for r in rows):
            p95 = statistics.median(float(r['after_p95_us']) / float(r['before_p95_us']) for r in rows)
            tail = f'{p95:6.3f}'
        unit = 'MiB/s' if bandwidth else 'ms/op'
        print(f'{name:23s} {unit} {medians[0]:10.3f} {medians[1]:11.3f} {ratio:11.3f} {tail:>9s}')


if __name__ == '__main__':
    if len(sys.argv) == 5:
        collect(*sys.argv[1:])
    elif len(sys.argv) != 2:
        sys.exit('usage: report.py [directory-prefix before-label after-label] paired.csv')
    report(sys.argv[-1])
