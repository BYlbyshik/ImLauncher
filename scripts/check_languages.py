"""Validate the bundled catalogs without extra Python dependencies."""
from pathlib import Path
import ast
from collections import Counter
import json
import re

ROOT = Path(__file__).resolve().parents[1]
LANGUAGES = ("ru", "be", "uk", "fr", "de", "it")

def read_po(path):
    records = {}
    entry = {}
    field = None
    def commit():
        if entry.get("msgid"):
            key = (entry.get("msgctxt", ""), entry["msgid"])
            if key in records:
                raise ValueError(f"{path}: duplicate entry {key!r}")
            records[key] = entry.get("msgstr", "")
        entry.clear()
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        line = line.strip()
        if not line:
            commit()
            field = None
        elif line.startswith("#"):
            continue
        elif line.startswith('"'):
            entry[field] += ast.literal_eval(line)
        else:
            field, value = line.split(" ", 1)
            if field not in ("msgctxt", "msgid", "msgstr"):
                raise ValueError(f"{path}: unsupported field {field}")
            entry[field] = ast.literal_eval(value)
    commit()
    return records

def placeholders(value):
    return Counter(re.findall(r"\{[^{}]*\}", value))

def run():
    reference = read_po(ROOT / "ui/lang/ru/LC_MESSAGES/imlauncher.po")
    native = set()
    pattern = re.compile(r'@tr\(\s*(?:("(?:\\.|[^"\\])*")\s*=>\s*)?("(?:\\.|[^"\\])*")')
    for source in (ROOT / "ui").rglob("*.slint"):
        for context, key in pattern.findall(source.read_text(encoding="utf-8")):
            native.add((json.loads(context) if context else "", json.loads(key)))
    assert not native-reference.keys(), f"Untranslated native UI keys: {native-reference.keys()}"
    runtime_keys = None
    for code in LANGUAGES:
        path = ROOT / f"ui/lang/{code}/LC_MESSAGES/imlauncher.po"
        entries = read_po(path)
        assert entries.keys() == reference.keys(), f"{code}: catalog keys differ"
        assert all(value.strip() for value in entries.values()), f"{code}: empty translation"
        for key, value in entries.items():
            assert placeholders(key[1]) == placeholders(value), f"{code}: placeholders in {key!r}"
            assert value.count("\n") == key[1].count("\n"), f"{code}: line breaks in {key!r}"
        if code != "ru":
            with (ROOT / f"src/lang/{code}.json").open(encoding="utf-8") as stream:
                messages = json.load(stream)
            if runtime_keys is None:
                runtime_keys = set(messages)
            assert set(messages) == runtime_keys, f"{code}: runtime keys differ"
            assert all(value.strip() for value in messages.values()), f"{code}: empty runtime translation"
            for key, value in messages.items():
                assert placeholders(key) == placeholders(value), f"{code}: runtime placeholders in {key!r}"
        print(f"{code}: {len(entries)} UI strings checked")
    # Existing Rust messages define the required set of runtime keys.
    literals = re.compile(r'locale::(?:text|message!)\(\s*("(?:\\.|[^"\\])*")\s*,\s*("(?:\\.|[^"\\])*")')
    required = set()
    for source in (ROOT / "src").rglob("*.rs"):
        for _, english in literals.findall(source.read_text(encoding="utf-8")):
            required.add(json.loads(english))
    with (ROOT / "src/lang/source.json").open(encoding="utf-8") as stream:
        source_messages = json.load(stream)
    required.update(source_messages.values())
    for source in (ROOT / "src").rglob("*.rs"):
        for literal in re.findall(r'crate::locale::(?:tr|formatted)\(\s*("(?:\\.|[^"\\])*")', source.read_text(encoding="utf-8")):
            key = json.loads(literal, strict=False)
            assert key in source_messages, f"{source}: source translation missing {key!r}"
    assert runtime_keys == required, f"Runtime messages differ: missing {required-runtime_keys}, extra {runtime_keys-required}"
    print(f"{len(required)} runtime messages checked in all added languages")

if __name__ == "__main__":
    run()
