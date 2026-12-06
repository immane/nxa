#!/usr/bin/env python3
"""Check the static site's translations without a browser or network."""

import html.parser
import json
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "website"
LOCALES = ("en", "zh-CN", "zh-TW", "ja", "ko", "de", "fr", "es", "ru", "pt-BR")
TAGS = {"a", "b", "code", "span", "strong", "em", "br"}
# Applied by i18n.js rather than a data-i18n attribute.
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
            _, _, key = pair.strip().partition(":")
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
    source = (SITE / "index.html").read_text(encoding="utf-8")
    used = used_keys(source) | JS_KEYS
    options = re.findall(r'<option value="([^"]+)"', source)
    if tuple(options) != LOCALES:
        raise ValueError(f"language select lists {options}, expected {list(LOCALES)}")

    locale_dirs = sorted(path.stem for path in (SITE / "i18n").glob("*.json"))
    if tuple(sorted(LOCALES)) != tuple(locale_dirs):
        raise ValueError(f"i18n files {locale_dirs}, expected {sorted(LOCALES)}")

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

    print(f"{len(LOCALES)} locales, {len(used)} keys each, markup balanced")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, json.JSONDecodeError) as error:
        sys.exit(f"website i18n check failed: {error}")
