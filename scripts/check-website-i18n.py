#!/usr/bin/env python3
"""Check the website's translations without a browser or network.

The Next.js source under website/app and website/components is the current
source of truth. While the legacy static page remains published, its
data-i18n keys are included too so the shared locale dictionaries stay
compatible with both trees.
"""

import html.parser
import json
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "website"
LOCALES = ("en", "zh-CN", "zh-TW", "ja", "ko", "de", "fr", "es", "ru", "pt-BR")
TAGS = {"a", "b", "code", "span", "strong", "em", "br"}
# Applied by i18n code rather than a data-i18n attribute.
JS_KEYS = {"meta.title", "meta.description", "nav.language", "ui.copy", "ui.copied", "ui.select"}


class Tags(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack = []
        self.errors = []

    def handle_starttag(self, tag, attrs):
        if tag not in TAGS:
            self.errors.append(f"unsupported tag <{tag}>")
        if tag != "br":
            self.stack.append(tag)

    def handle_endtag(self, tag):
        if tag not in TAGS or tag == "br":
            self.errors.append(f"unexpected </{tag}>")
        elif not self.stack or self.stack[-1] != tag:
            self.errors.append(f"mismatched </{tag}>")
        else:
            self.stack.pop()


def used_keys(source):
    plain = set(re.findall(r'data-i18n="([^"]+)"', source))
    attributed = set()
    for spec in re.findall(r'data-i18n-attr="([^"]+)"', source):
        for pair in spec.split(","):
            _, _, key = pair.partition(":")
            attributed.add(key.strip())
    return plain | attributed


def check_markup(key, value):
    parser = Tags()
    parser.feed(value)
    if parser.stack:
        raise ValueError(f"{key}: unclosed tags {parser.stack}")
    if parser.errors:
        raise ValueError(f"{key}: {parser.errors[0]}")
    for match in re.finditer(r"<a\b[^>]*>", value):
        if "href=" not in match.group(0):
            raise ValueError(f"{key}: <a> without href")


def main():
    source_files = []
    for directory in (SITE / "app", SITE / "components"):
        if directory.exists():
            source_files.extend(
                path for path in sorted(directory.rglob("*"))
                if path.is_file() and path.suffix in {".js", ".jsx", ".ts", ".tsx"}
            )
    if not source_files:
        raise ValueError("no Next.js source files found under website/app or website/components")
    next_source = "\n".join(path.read_text(encoding="utf-8") for path in source_files)

    expected_locale_options = tuple(
        re.findall(r'\bid:\s*"([^"]+)"', next_source.split("export const LOCALES = [", 1)[1].split("];", 1)[0])
    )
    if expected_locale_options != LOCALES:
        raise ValueError(f"Next language list {expected_locale_options}, expected {list(LOCALES)}")

    legacy_path = SITE / "index.html"
    legacy = legacy_path.read_text(encoding="utf-8") if legacy_path.exists() else ""
    if legacy:
        options = tuple(re.findall(r'<option value="([^"]+)"', legacy))
        if options != LOCALES:
            raise ValueError(f"legacy language select lists {options}, expected {list(LOCALES)}")

    locale_dirs = sorted(path.stem for path in (SITE / "i18n").glob("*.json"))
    if tuple(sorted(LOCALES)) != tuple(locale_dirs):
        raise ValueError(f"i18n files {locale_dirs}, expected {sorted(LOCALES)}")

    en = json.loads((SITE / "i18n" / "en.json").read_text(encoding="utf-8"))
    en_keys = set(en)
    # Any key used in the Next source or legacy page must exist in en.json.
    # Collect quoted strings from Next source and intersect with en.json keys;
    # this catches both t('key') calls and key maps in data tables.
    source_strings = set(re.findall(r'"([^"\\]*(?:\\.[^"\\]*)*)"', next_source))
    source_strings.update(re.findall(r"'([^'\\]*(?:\\.[^'\\]*)*)'", next_source))
    used_next = source_strings & en_keys
    used_legacy = (used_keys(legacy) if legacy else set())
    referenced = used_next | used_legacy | JS_KEYS
    unknown = sorted(referenced - en_keys)
    if unknown:
        raise ValueError(f"source uses unknown i18n keys: {unknown[:5]}")
    unused = sorted(en_keys - referenced)
    if unused:
        raise ValueError(f"i18n keys are not used by Next or legacy source: {unused[:5]}")
    used = en_keys

    messages = {}
    for locale in LOCALES:
        path = SITE / "i18n" / f"{locale}.json"
        data = json.loads(path.read_text(encoding="utf-8"))
        messages[locale] = data
        if set(data) != used:
            missing = sorted(used - set(data))
            extra = sorted(set(data) - used)
            raise ValueError(f"{locale}: missing {missing[:3]}, unused {extra[:3]}")
        for key, value in data.items():
            if not isinstance(value, str) or not value.strip():
                raise ValueError(f"{locale}:{key}: empty value")
            check_markup(f"{locale}:{key}", value)

    en = messages["en"]
    for locale in LOCALES[1:]:
        if messages[locale].keys() != en.keys():
            raise ValueError(f"{locale}: key order differs from en")

    for locale in LOCALES:
        for key, value in messages[locale].items():
            if re.search(r"TODO|FIXME|Lorem ipsum", value):
                raise ValueError(f"{locale}:{key}: placeholder text")

    print(f"Next+legacy sources: {len(LOCALES)} locales, {len(used)} keys each, markup balanced")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, json.JSONDecodeError) as error:
        sys.exit(f"website i18n check failed: {error}")
