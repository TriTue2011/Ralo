"""Exercise the actual Rust dedup SQL with SQLite, without a Rust build."""
import json
import os
from pathlib import Path
import re
import sqlite3
import time
import unittest


ROOT = Path(__file__).resolve().parents[1]
SOURCE = Path(os.environ.get("WS_DEAF_STORE_SOURCE", ROOT / "src/store.rs"))
TS = 1796526936.0


def rust_const(source, name):
    m = re.search(r'const ' + name + r': &str = "((?:[^"\\]|\\.)*)";', source, re.S)
    assert m, name
    # Rust: backslash + newline bỏ luôn khoảng trắng đầu dòng kế tiếp
    return re.sub(r'\\\n\s*', '', m.group(1))


class WsDeafStoreSqlTests(unittest.TestCase):
    def setUp(self):
        source = SOURCE.read_text()
        self.query = rust_const(source, "CLIENT_ID_DEDUP_SQL")
        self.assertEqual(source.count("CLIENT_ID_DEDUP_SQL"), 3)  # khai báo + đường ghi lẻ + đường ghi theo lô
        schema = rust_const(source, "SCHEMA") if "const SCHEMA" in source else None
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        if schema:
            self.db.executescript(schema)
        else:
            self.db.execute("CREATE TABLE messages (thread_type TEXT, thread_id TEXT, dedup_key TEXT, sender_id TEXT, "
                            "msg_id TEXT, global_msg_id TEXT, msg_type TEXT, content TEXT, ts REAL, raw_json TEXT)")

    def insert(self, raw, ts=TS, key="id:G:peer", msg_id="G", thread="thread", sender="peer"):
        self.db.execute("INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) "
                        "VALUES (?,?,?,?,?,?,?,?,?,?)", ("group", thread, key, sender, msg_id, "", "", "", ts, json.dumps(raw)))

    def find(self, cid, sender="peer", thread="thread", ts=TS):
        return self.db.execute(self.query, ("group", thread, cid, sender, sender, ts)).fetchone()

    def test_poll_global_then_ws_client_leaves_one_row(self):
        self.insert({"id": "G", "client_id": "C", "raw": {"msgId": "G", "cliMsgId": "C"}})
        self.assertIsNotNone(self.find("C"))

    def test_alias_forms_and_sender_thread_isolation(self):
        for raw in ({"client_id": 123}, {"raw": {"cliMsgId": 123}}, {"raw": {"cliMsgID": "123"}}):
            self.db.execute("DELETE FROM messages")
            self.insert(raw)
            with self.subTest(raw=raw):
                self.assertIsNotNone(self.find("123"))
                self.assertIsNone(self.find("123", sender="other"))
                self.assertIsNone(self.find("123", thread="other"))

    def test_existing_msg_id_fallback_is_preserved(self):
        self.insert({})
        self.assertIsNotNone(self.find("G"))
        self.assertIsNotNone(self.find("G", ts=0.0))  # nhánh msg_id không phụ thuộc giờ

    def test_client_id_window(self):
        self.insert({"raw": {"cliMsgId": "C"}}, msg_id="")
        self.assertIsNotNone(self.find("C", ts=TS + 599))
        self.assertIsNone(self.find("C", ts=TS + 601))
        self.assertIsNotNone(self.find("C", ts=0.0))  # tin thiếu giờ: vẫn đối chiếu trong các hàng mới nhất

    def test_missing_time_poll_then_ws_leaves_one_row(self):
        self.insert({"id": "G", "client_id": "C", "raw": {"msgId": "G", "cliMsgId": "C"}})
        if self.find("C", ts=0.0) is None:
            self.insert({}, key="id:C:peer", msg_id="C")
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM messages").fetchone()[0], 1)

    def test_client_branch_uses_time_index_and_is_fast(self):
        rows = [("group", "thread", f"k{i}", "peer", f"m{i}", "", "", "", TS - 50000 + i,
                 json.dumps({"raw": {"cliMsgId": f"c{i}", "pad": "x" * 1000}})) for i in range(50000)]
        self.db.executemany("INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) "
                            "VALUES (?,?,?,?,?,?,?,?,?,?)", rows)
        plan = " | ".join(r[-1] for r in self.db.execute("EXPLAIN QUERY PLAN " + self.query, ("group", "thread", "nope", "peer", "peer", TS)))
        self.assertIn("idx_messages_thread_ts", plan)
        start = time.perf_counter()
        for _ in range(20):
            self.assertIsNone(self.find("nope"))
        per_query_ms = (time.perf_counter() - start) * 1000 / 20
        self.assertLess(per_query_ms, 5.0, plan)
        start = time.perf_counter()
        for _ in range(20):
            self.assertIsNone(self.find("nope", ts=0.0))
        self.assertLess((time.perf_counter() - start) * 1000 / 20, 10.0)  # thiếu giờ: chỉ 500 hàng mới nhất


if __name__ == "__main__":
    unittest.main()
