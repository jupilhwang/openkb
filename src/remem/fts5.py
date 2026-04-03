import sqlite3
import time
from collections import defaultdict
from .types import Document, SearchResult


class FTS5Search:
    """SQLite FTS5 with trigram tokenizer for substring matching + CJK support.

    Args:
        db_path: Path to the SQLite database file.
        table_prefix: Optional prefix for all table names (e.g. "mem_").
            Allows multiple FTS5 instances to share a single database file
            without table name conflicts.
    """

    RRF_K = 60

    def __init__(self, db_path: str, table_prefix: str = ""):
        self._db_path = db_path
        self._conn: sqlite3.Connection | None = None
        self._tokenizer: str = "trigram"
        self._prefix = table_prefix
        # Derived table names
        self._tbl_docs = f"{table_prefix}documents"
        self._tbl_fts = f"{table_prefix}documents_fts"
        self._tbl_porter = f"{table_prefix}docs_porter"

    # ---- Lifecycle ---------------------------------------------------------

    def open(self) -> None:
        self._conn = sqlite3.connect(self._db_path, check_same_thread=False)
        self._conn.execute("PRAGMA journal_mode=WAL")
        self._conn.execute(f"""
            CREATE TABLE IF NOT EXISTS {self._tbl_docs} (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL,
                indexed_at INTEGER NOT NULL DEFAULT 0,
                modified_at INTEGER NOT NULL DEFAULT 0,
                content_type TEXT NOT NULL DEFAULT ''
            )
        """)
        # Migrate existing tables: add missing columns
        for col, default in [("modified_at", "0"), ("content_type", "''")]:
            try:
                self._conn.execute(
                    f"ALTER TABLE {self._tbl_docs} ADD COLUMN {col} DEFAULT {default}"
                )
            except sqlite3.OperationalError:
                pass
        # Try trigram tokenizer first; fall back to unicode61 if unavailable
        try:
            self._conn.execute(f"""
                CREATE VIRTUAL TABLE IF NOT EXISTS {self._tbl_fts}
                USING fts5(id UNINDEXED, content, tokenize='trigram')
            """)
            self._tokenizer = "trigram"
        except sqlite3.OperationalError:
            self._conn.execute(f"""
                CREATE VIRTUAL TABLE IF NOT EXISTS {self._tbl_fts}
                USING fts5(id UNINDEXED, content, tokenize='unicode61')
            """)
            self._tokenizer = "unicode61"
        # Porter stemming table for English inflection matching
        self._conn.execute(f"""
            CREATE VIRTUAL TABLE IF NOT EXISTS {self._tbl_porter}
            USING fts5(doc_id UNINDEXED, title, content, tokenize='porter unicode61')
        """)
        self._conn.commit()

    def close(self) -> None:
        if self._conn:
            self._conn.close()
            self._conn = None

    # ---- Indexing ----------------------------------------------------------

    def index_documents(self, docs: list[Document], content_type: str = "") -> None:
        assert self._conn is not None
        for doc in docs:
            ct = content_type or getattr(doc, "content_type", "")
            self._upsert(doc, content_type=ct)
        self._conn.commit()

    def upsert_document(self, doc: Document) -> None:
        assert self._conn is not None
        self._upsert(doc, content_type=getattr(doc, "content_type", ""))
        self._conn.commit()

    def remove_document(self, doc_id: str) -> None:
        assert self._conn is not None
        self._conn.execute(f"DELETE FROM {self._tbl_fts} WHERE id = ?", (doc_id,))
        self._conn.execute(
            f"DELETE FROM {self._tbl_porter} WHERE doc_id = ?", (doc_id,)
        )
        self._conn.execute(f"DELETE FROM {self._tbl_docs} WHERE id = ?", (doc_id,))
        self._conn.commit()

    def index_documents_incremental(self, docs: list[Document]) -> tuple[int, int, int]:
        """Index only new/changed docs and remove deleted ones.

        Returns (new_count, updated_count, deleted_count).
        """
        assert self._conn is not None
        stored = self.get_all_modified_at()
        incoming_ids = {d.id for d in docs}

        new_docs: list[Document] = []
        changed_docs: list[Document] = []
        for doc in docs:
            if doc.id not in stored:
                new_docs.append(doc)
            elif doc.modified_at > stored[doc.id]:
                changed_docs.append(doc)

        deleted_ids = [sid for sid in stored if sid not in incoming_ids]

        self._batch_upsert(new_docs + changed_docs)

        if deleted_ids:
            placeholders = ",".join(["?"] * len(deleted_ids))
            self._conn.execute(
                f"DELETE FROM {self._tbl_fts} WHERE id IN ({placeholders})",
                deleted_ids,
            )
            self._conn.execute(
                f"DELETE FROM {self._tbl_porter} WHERE doc_id IN ({placeholders})",
                deleted_ids,
            )
            self._conn.execute(
                f"DELETE FROM {self._tbl_docs} WHERE id IN ({placeholders})",
                deleted_ids,
            )
            self._conn.commit()

        return (len(new_docs), len(changed_docs), len(deleted_ids))

    # ---- Search ------------------------------------------------------------

    def search(
        self, query: str, limit: int = 5, content_type: str = ""
    ) -> list[SearchResult]:
        if not query.strip():
            return []
        assert self._conn is not None

        trigram_results = self._search_trigram(query, limit * 3)
        porter_results = self._search_porter(query, limit * 3)
        fused = self._mini_rrf(trigram_results, porter_results)

        if content_type:
            ct_ids = self._get_ids_by_content_type(content_type)
            fused = [r for r in fused if r.id in ct_ids]

        return fused[:limit]

    def _search_trigram(self, query: str, limit: int) -> list[SearchResult]:
        """Search the trigram FTS5 table."""
        escaped = query.replace('"', '""')
        try:
            rows = self._conn.execute(
                f"SELECT id, rank FROM {self._tbl_fts} WHERE {self._tbl_fts} MATCH ? ORDER BY rank LIMIT ?",
                (f'"{escaped}"', limit),
            ).fetchall()
        except sqlite3.OperationalError:
            return []
        return [SearchResult(id=r[0], score=-r[1] if r[1] < 0 else r[1]) for r in rows]

    def _search_porter(self, query: str, limit: int) -> list[SearchResult]:
        """Search the porter-stemmed FTS5 table."""
        try:
            rows = self._conn.execute(
                f"SELECT doc_id, rank FROM {self._tbl_porter} WHERE {self._tbl_porter} MATCH ? ORDER BY rank LIMIT ?",
                (query, limit),
            ).fetchall()
        except sqlite3.OperationalError:
            return []
        return [SearchResult(id=r[0], score=-r[1] if r[1] < 0 else r[1]) for r in rows]

    def _mini_rrf(
        self,
        trigram: list[SearchResult],
        porter: list[SearchResult],
    ) -> list[SearchResult]:
        """Fuse trigram and porter results using RRF."""
        rrf: dict[str, float] = defaultdict(float)
        for rank, r in enumerate(trigram):
            rrf[r.id] += 1.0 / (self.RRF_K + rank + 1)
        for rank, r in enumerate(porter):
            rrf[r.id] += 1.0 / (self.RRF_K + rank + 1)
        ranked = sorted(rrf.items(), key=lambda x: x[1], reverse=True)
        return [SearchResult(id=doc_id, score=score) for doc_id, score in ranked]

    def _get_ids_by_content_type(self, content_type: str) -> set[str]:
        """Return set of doc_ids matching a content_type."""
        rows = self._conn.execute(
            f"SELECT id FROM {self._tbl_docs} WHERE content_type = ?", (content_type,)
        ).fetchall()
        return {r[0] for r in rows}

    # ---- Retrieval ---------------------------------------------------------

    def get_document(self, doc_id: str) -> Document | None:
        assert self._conn is not None
        row = self._conn.execute(
            f"SELECT id, content, path FROM {self._tbl_docs} WHERE id = ?", (doc_id,)
        ).fetchone()
        return Document(id=row[0], content=row[1], path=row[2]) if row else None

    def load_all_documents(self) -> list[Document]:
        assert self._conn is not None
        rows = self._conn.execute(
            f"SELECT id, content, path FROM {self._tbl_docs}"
        ).fetchall()
        return [Document(id=r[0], content=r[1], path=r[2]) for r in rows]

    def get_modified_at(self, doc_id: str) -> int | None:
        assert self._conn is not None
        row = self._conn.execute(
            f"SELECT modified_at FROM {self._tbl_docs} WHERE id = ?", (doc_id,)
        ).fetchone()
        return row[0] if row else None

    def get_all_modified_at(self) -> dict[str, int]:
        """Return {doc_id: modified_at} for all stored documents."""
        assert self._conn is not None
        rows = self._conn.execute(
            f"SELECT id, modified_at FROM {self._tbl_docs}"
        ).fetchall()
        return {row[0]: row[1] for row in rows}

    # ---- Private -----------------------------------------------------------

    def _upsert(self, doc: Document, content_type: str = "") -> None:
        now = int(time.time() * 1000)
        ct = content_type or getattr(doc, "content_type", "")
        # Remove old FTS entries first to avoid duplicates
        self._conn.execute(f"DELETE FROM {self._tbl_fts} WHERE id = ?", (doc.id,))
        self._conn.execute(
            f"DELETE FROM {self._tbl_porter} WHERE doc_id = ?", (doc.id,)
        )
        # Upsert metadata table
        self._conn.execute(
            f"""
            INSERT INTO {self._tbl_docs} (id, path, content, indexed_at, modified_at, content_type)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                path=excluded.path,
                content=excluded.content,
                indexed_at=excluded.indexed_at,
                modified_at=excluded.modified_at,
                content_type=excluded.content_type
            """,
            (doc.id, doc.path, doc.content, now, doc.modified_at, ct),
        )
        # Insert fresh FTS entries into both tables
        self._conn.execute(
            f"INSERT INTO {self._tbl_fts} (id, content) VALUES (?, ?)",
            (doc.id, doc.content),
        )
        title = doc.path.rsplit("/", 1)[-1] if doc.path else ""
        self._conn.execute(
            f"INSERT INTO {self._tbl_porter} (doc_id, title, content) VALUES (?, ?, ?)",
            (doc.id, title, doc.content),
        )

    def _batch_upsert(self, docs: list[Document]) -> None:
        if not docs:
            return
        now = int(time.time() * 1000)
        ids = [d.id for d in docs]
        placeholders = ",".join(["?"] * len(ids))
        self._conn.execute(
            f"DELETE FROM {self._tbl_fts} WHERE id IN ({placeholders})", ids
        )
        self._conn.execute(
            f"DELETE FROM {self._tbl_porter} WHERE doc_id IN ({placeholders})", ids
        )
        self._conn.execute(
            f"DELETE FROM {self._tbl_docs} WHERE id IN ({placeholders})", ids
        )
        self._conn.executemany(
            f"INSERT INTO {self._tbl_docs} (id, path, content, indexed_at, modified_at, content_type)"
            " VALUES (?, ?, ?, ?, ?, ?)",
            [
                (
                    d.id,
                    d.path,
                    d.content,
                    now,
                    d.modified_at,
                    getattr(d, "content_type", ""),
                )
                for d in docs
            ],
        )
        self._conn.executemany(
            f"INSERT INTO {self._tbl_fts} (id, content) VALUES (?, ?)",
            [(d.id, d.content) for d in docs],
        )
        self._conn.executemany(
            f"INSERT INTO {self._tbl_porter} (doc_id, title, content) VALUES (?, ?, ?)",
            [
                (d.id, d.path.rsplit("/", 1)[-1] if d.path else "", d.content)
                for d in docs
            ],
        )
        self._conn.commit()
