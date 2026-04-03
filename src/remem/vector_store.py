"""Unified vector storage and search using sqlite-vec."""

import hashlib
import logging
import os
import sqlite3
import struct
from pathlib import Path

import sqlite_vec

logger = logging.getLogger(__name__)


class VectorStore:
    """SQLite-backed vector storage with native cosine similarity search via sqlite-vec.

    Enters degraded mode (no vector search) if sqlite_vec fails to load,
    allowing the MCP server to stay up for non-vector features.
    """

    def __init__(self, db_path: str | None = None, model: str = "bge-m3:latest"):
        if db_path is None:
            cache_dir = Path.home() / ".cache" / "opencode-remem"
            cache_dir.mkdir(parents=True, exist_ok=True)
            db_path = str(cache_dir / "embeddings.sqlite")
        self._db_path = db_path
        self._model = model
        self._vec_available = False
        self._conn = self._open_connection(db_path)

    def _open_connection(self, db_path: str) -> sqlite3.Connection | None:
        """Open SQLite connection with sqlite_vec, recovering from corrupt DB.

        Returns None (with _vec_available=False) if all recovery attempts fail,
        putting the store into fully-degraded no-op mode.
        """
        try:
            return self._try_open(db_path)
        except sqlite3.DatabaseError:
            logger.warning("Corrupt SQLite DB at %s — recreating", db_path)
            try:
                os.remove(db_path)
            except OSError:
                pass
            try:
                return self._try_open(db_path)
            except Exception as exc:
                logger.error(
                    "Cannot recover corrupt DB at %s — degrading to no-op mode: %s",
                    db_path,
                    exc,
                )
                self._vec_available = False
                return None

    def _try_open(self, db_path: str) -> sqlite3.Connection:
        """Attempt to open connection and load sqlite_vec extension."""
        conn = sqlite3.connect(db_path)
        try:
            conn.enable_load_extension(True)
            sqlite_vec.load(conn)
            conn.enable_load_extension(False)
            self._vec_available = True
        except (OSError, sqlite3.OperationalError) as e:
            logger.warning(
                "sqlite_vec extension unavailable — vector search disabled: %s", e
            )
            self._vec_available = False
        conn.execute("PRAGMA journal_mode=WAL")
        self._create_table(conn)
        return conn

    def _create_table(self, conn: sqlite3.Connection | None = None) -> None:
        target = conn if conn is not None else self._conn
        target.execute("""
            CREATE TABLE IF NOT EXISTS vec_embeddings (
                doc_id TEXT NOT NULL,
                model TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                embedding BLOB NOT NULL,
                PRIMARY KEY (doc_id, model)
            )
        """)
        target.execute(
            "CREATE INDEX IF NOT EXISTS idx_vec_model ON vec_embeddings(model)"
        )
        target.commit()

    @staticmethod
    def _content_hash(content: str) -> str:
        return hashlib.sha256(content.encode()).hexdigest()[:16]

    @staticmethod
    def _serialize(vec: list[float]) -> bytes:
        return struct.pack(f"{len(vec)}f", *vec)

    @staticmethod
    def _deserialize(blob: bytes) -> list[float]:
        n = len(blob) // 4
        return list(struct.unpack(f"{n}f", blob))

    def get(self, doc_id: str, content: str) -> list[float] | None:
        """Get cached embedding if content hash matches."""
        if not self._vec_available:
            return None
        row = self._conn.execute(
            "SELECT content_hash, embedding FROM vec_embeddings WHERE doc_id = ? AND model = ?",
            (doc_id, self._model),
        ).fetchone()
        if row is None:
            return None
        if row[0] != self._content_hash(content):
            return None
        return self._deserialize(row[1])

    def put(self, doc_id: str, content: str, embedding: list[float]) -> None:
        """Store an embedding (upsert). No-op in degraded mode."""
        if not self._vec_available:
            return
        self._conn.execute(
            "INSERT OR REPLACE INTO vec_embeddings (doc_id, model, content_hash, embedding) VALUES (?, ?, ?, ?)",
            (
                doc_id,
                self._model,
                self._content_hash(content),
                self._serialize(embedding),
            ),
        )
        self._conn.commit()

    def put_batch(self, items: list[tuple[str, str, list[float]]]) -> None:
        """Store multiple embeddings in a single transaction."""
        if not items or not self._vec_available:
            return
        for doc_id, content, embedding in items:
            self._conn.execute(
                "INSERT OR REPLACE INTO vec_embeddings (doc_id, model, content_hash, embedding) VALUES (?, ?, ?, ?)",
                (
                    doc_id,
                    self._model,
                    self._content_hash(content),
                    self._serialize(embedding),
                ),
            )
        self._conn.commit()

    def remove(self, doc_id: str) -> None:
        """Remove a cached embedding."""
        if not self._vec_available:
            return
        self._conn.execute(
            "DELETE FROM vec_embeddings WHERE doc_id = ? AND model = ?",
            (doc_id, self._model),
        )
        self._conn.commit()

    def search(self, query_vec: list[float], limit: int = 5) -> list[tuple[str, float]]:
        """Return [(doc_id, distance)] sorted by ascending cosine distance using sqlite-vec."""
        if not self._vec_available:
            return []
        rows = self._conn.execute(
            """SELECT doc_id, vec_distance_cosine(embedding, ?) AS distance
               FROM vec_embeddings WHERE model = ?
               ORDER BY distance ASC LIMIT ?""",
            (self._serialize(query_vec), self._model, limit),
        ).fetchall()
        return [(row[0], row[1]) for row in rows]

    def has(self, doc_id: str) -> bool:
        """Check if doc_id exists in the store for current model."""
        if not self._vec_available:
            return False
        row = self._conn.execute(
            "SELECT 1 FROM vec_embeddings WHERE doc_id = ? AND model = ?",
            (doc_id, self._model),
        ).fetchone()
        return row is not None

    def close(self) -> None:
        """Close the SQLite connection (idempotent)."""
        if self._conn is not None:
            self._conn.close()
            self._conn = None
