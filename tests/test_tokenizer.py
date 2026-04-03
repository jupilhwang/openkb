from remem.tokenizer import tokenize


def test_english_basic():
    assert tokenize("Hello World") == ["hello", "world"]


def test_korean_morphemes():
    tokens = tokenize("안녕하세요 형태소분석기입니다")
    # kiwipiepy should split into morphemes
    assert "안녕" in tokens
    assert "형태소" in tokens


def test_mixed_korean_english():
    tokens = tokenize("Python 프로그래밍 가이드")
    assert "python" in tokens
    assert len([t for t in tokens if any("\uac00" <= c <= "\ud7af" for c in t)]) > 0


def test_strips_punctuation():
    tokens = tokenize("hello, world! foo-bar")
    assert "hello" in tokens
    assert "world" in tokens


def test_empty_string():
    assert tokenize("") == []


def test_cjk_chinese():
    tokens = tokenize("数据库设计")
    assert len(tokens) > 0


def test_numbers_preserved():
    tokens = tokenize("version 3.11")
    assert "version" in tokens
