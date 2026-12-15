"""Run the production Drive identity/segment SQL without building Rust.
DRIVE_SQL_REF=HEAD runs the same regressions against the original source.
"""
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DriveIdentitySqlTests(unittest.TestCase):
    def setUp(self):
        ref = os.environ.get("DRIVE_SQL_REF")
        source = (subprocess.check_output(["git", "show", f"{ref}:src/store.rs"], cwd=ROOT).decode()
                  if ref else (ROOT / "src/store.rs").read_text())
        self.source = source
        self.blocks = re.findall(r'conn.execute_batch\("(.*?)"\)\?;', source, re.S)
        self.lookup = re.search(r'query_row\("(SELECT dedup_key FROM drive_identities.*?)",params!', source)
        self.export = re.search(r'conn.prepare\("(SELECT DISTINCT c.thread_type.*?)"\)', source).group(1)
        self.lookup = self.lookup.group(1) if self.lookup else None

    def db(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute("CREATE TABLE messages(thread_type TEXT,thread_id TEXT,dedup_key TEXT,sender_id TEXT,msg_id TEXT,global_msg_id TEXT,msg_type TEXT,content TEXT,ts REAL,raw_json TEXT)")
        for block in self.blocks:
            if block.startswith("CREATE TABLE IF NOT EXISTS drive_"):
                db.executescript(block)
        return db

    def find(self, db, thread, key, ids):
        if self.lookup:
            return db.execute(self.lookup, ("user", thread, key, *ids)).fetchone()
        # The old merge only resolves IDs while content exists, never tombstones.
        return db.execute("SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=?", ("user", thread, key)).fetchone()

    def insert(self, db, key, mid, cid="", thread="peer"):
        db.execute("INSERT INTO messages VALUES(?,?,?,?,?,?,?,?,?,?)",
                   ("user", thread, key, "sender", mid, "", "text", "original", 1,
                    json.dumps({"raw": {"msgId": mid, "cliMsgId": cid}})))

    def test_delete_exports_ids_and_matches_other_machine_key(self):
        a, b = self.db(), self.db()
        self.insert(a, "server-key", "server", "client")
        self.insert(b, "client-key", "client")
        a.execute("DELETE FROM messages")
        row = a.execute(self.export, (0, 100)).fetchone()
        self.assertIsNone(row[3])
        ids = json.loads(row[5]) if len(row) > 5 else ["", "", ""]
        found = self.find(b, "peer", row[2], ids)
        key = found[0] if found else row[2]
        b.execute("DELETE FROM messages WHERE dedup_key=?", (key,))
        self.assertEqual(b.execute("SELECT count(*) FROM messages").fetchone()[0], 0)

    def test_tombstone_identity_survives_and_is_thread_scoped(self):
        db = self.db()
        self.insert(db, "server-key", "server", "client")
        db.execute("DELETE FROM messages")
        self.assertEqual(self.find(db, "peer", "client-key", ["client", "", ""]), ("server-key",))
        self.assertIsNone(self.find(db, "other", "client-key", ["client", "", ""]))

    def test_merge_identity_is_not_overwritten_by_delete_trigger(self):
        ref = os.environ.get("DRIVE_SQL_REF")
        source = (subprocess.check_output(["git", "show", f"{ref}:src/store.rs"], cwd=ROOT).decode()
                  if ref else (ROOT / "src/store.rs").read_text())
        upsert = re.search(r'tx.execute\("(INSERT INTO drive_identities VALUES.*?)",params!', source)
        db = self.db()
        self.insert(db, "client-key", "client")
        if upsert:
            db.execute(upsert.group(1), ("user", "peer", "client-key", "server", "", "client"))
        db.execute("DELETE FROM messages")
        row = db.execute(self.export, (0, 100)).fetchone()
        ids = json.loads(row[5]) if len(row) > 5 else []
        self.assertEqual(ids, ["server", "", "client"])

    def test_existing_database_backfills_identities(self):
        db = self.db()
        self.insert(db, "key", "server", "client")
        if self.lookup:
            db.execute("DELETE FROM drive_identities")
        for block in self.blocks:
            if block.startswith("CREATE TABLE IF NOT EXISTS drive_identities"):
                db.executescript(block)
        db.execute("DELETE FROM messages")
        self.assertEqual(self.find(db, "peer", "other", ["client", "", ""]), ("key",))

    def test_client_only_tombstone_learns_server_alias_from_stale_snapshot(self):
        self.check_stale_snapshots([
            ("client-key", ["client", "", ""], 30, False),
            ("combined-key", ["server", "", "client"], 10, True),
            ("server-only-key", ["server", "", ""], 20, True),
        ], "client-key")

    def test_tombstone_then_client_then_server_snapshot_stays_deleted(self):
        self.check_stale_snapshots([
            ("server-key", ["server", "", "client"], 30, False),
            ("client-key", ["client", "", ""], 10, True),
            ("server-only-key", ["server", "", ""], 20, True),
        ], "server-key")

    def check_stale_snapshots(self, segments, expected_key):
        # Execute production SQL in production order, including the tombstone guard.
        merge = self.source.split("pub fn drive_merge(", 1)[1].split("tx.commit()?", 1)[0]
        statements = list(re.finditer(r'tx.execute\("(.*?)",params!', merge))
        guard = merge.index("if row.is_some() && old.is_some() && !exists {continue;}")
        version_sql = re.search(r'query_row\("(SELECT stamp.*?)",params!', merge).group(1)
        exists_sql = re.search(r'query_row\("(SELECT EXISTS.*?)",params!', merge).group(1)
        db = self.db()
        for key, ids, stamp, live in segments:
            found = self.find(db, "peer", key, ids)
            key = found[0] if found else key
            base = ("user", "peer", key)
            # These reads do not depend on the identity upsert.
            old = db.execute(version_sql, base).fetchone()
            exists = db.execute(exists_sql, base).fetchone()[0]
            for statement in statements:
                if statement.start() > guard and live and old is not None and not exists:
                    break
                sql = statement.group(1)
                if sql.startswith(("INSERT INTO drive_identities", "INSERT OR IGNORE INTO drive_aliases")):
                    args = (*base, *ids)
                elif sql.startswith("DELETE FROM messages"):
                    args = base
                elif sql.startswith("INSERT INTO messages"):
                    args = (*base, "sender", ids[0], ids[1], "text", "stale", 1,
                            json.dumps({"raw": {"msgId": ids[0], "cliMsgId": ids[2]}}))
                    if not live:
                        continue
                elif sql.startswith("INSERT OR REPLACE INTO drive_versions"):
                    args = (*base, stamp)
                else:
                    self.fail(f"Unhandled merge SQL: {sql}")
                db.execute(sql, args)
        self.assertEqual(db.execute("SELECT count(*) FROM messages").fetchone()[0], 0)
        self.assertEqual(self.find(db, "peer", "unknown", ["server", "", ""]), (expected_key,))
        self.assertEqual(self.find(db, "peer", "unknown", ["client", "", ""]), (expected_key,))


if __name__ == "__main__":
    unittest.main()
