# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate two temporary translation units in an empty build directory."""

import sys
from hashlib import sha256
from pathlib import Path

if len(sys.argv) != 3:
    raise SystemExit("usage: prepare.py PATH/sqlite3.c PATH/vfs.c")


def replace(src, before, after):
    if src.count(before) != 1:
        raise ValueError("unexpected source: " + before)
    return src.replace(before, after)


src = Path(sys.argv[1]).read_bytes()
if (
    sha256(src).hexdigest()
    != "d16663a4682aed21b2e595c68d94758b94c1efba655636093cf18f12b4c1df5a"
):
    raise ValueError("use the baseline SQLite 3.55.0 amalgamation")
s = src.decode()
marker = "SQLITE_PRIVATE void sqlite3OsClose(sqlite3_file *pId){"
s = replace(
    s,
    marker,
    """extern double probe_now(void);
extern void probe_open(void*, int);
extern void probe_ahead(sqlite3_file*, i64, int);
extern void probe_io(void*, char, i64, int, int, double);
"""
    + marker,
)
marker = "  rc = pVfs->xOpen(pVfs, zPath, pFile, flags & 0x1087f7f, pFlagsOut);"
s = replace(s, marker, marker + "\n  if(!rc) probe_open(pFile, flags);")
for op, expr, args in [
    ("R", "id->pMethods->xRead(id, pBuf, amt, offset)", "offset, amt"),
    ("W", "id->pMethods->xWrite(id, pBuf, amt, offset)", "offset, amt"),
    ("T", "id->pMethods->xTruncate(id, size)", "size, 0"),
    ("S", "flags ? id->pMethods->xSync(id, flags) : SQLITE_OK", "0, flags"),
]:
    pre = "  probe_ahead(id, offset, amt);\n" if op == "R" else ""
    s = replace(
        s,
        "  return " + expr + ";",
        pre
        + f"""  double before = probe_now();
  int code = {expr};
  probe_io(id, '{op}', {args}, code, probe_now() - before);
  return code;""",
    )
with open("sql-probe.c", "x") as f:
    f.write(s)

b = Path(sys.argv[2]).read_text()
marker = "static void database(void) {"
helpers = Path(__file__).with_name("probes.inc").read_text()
b = replace(b, marker, helpers + marker)
# Set phase only for timed SQL statements. Keep verify, close and prepare outside.
b = replace(
    b,
    "static double times[8192]",
    "static const char *phase;\nstatic double times[8192]",
)
b = replace(b, "int reps = (num);", "int reps = (num); phase = (label);")
b = replace(
    b,
    "report(label, reps, bytes, now() - start, times);",
    "report(label, reps, bytes, now() - start, times); phase = NULL;",
)
b = replace(
    b,
    '(!strcmp(argv[2], "sweep") || !strcmp(argv[2], "edge"))',
    '!strcmp(argv[2], "ahead")',
)
i = b.index("    if (argc == 3) {")
j = b.index('    CHECK(!chdir(".."));', i)
b = (
    b[:i]
    + """    ahead = argc == 3;
    database();
    if (!ahead) order_tests();
    dump_events();
"""
    + b[j:]
)
with open("probe.c", "x") as f:
    f.write(b)
