"""
Fixes words that speech models keep mishearing: replacements.txt, one rule per line,

    what to write: what the model writes instead, another variant

Variants match whole words in any letter case. Empty lines and lines starting with # are skipped.
"""

import re
from pathlib import Path


def parse_replacements(source: str) -> dict[str, str]:
    """Maps every variant (lower case, single spaces) to its replacement."""
    replacements: dict[str, str] = {}
    for number, line in enumerate(source.splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        replacement, _, variants = line.partition(":")
        keys = [key for variant in variants.split(",") if (key := _normalize(variant))]
        if not (keys and replacement.strip()):
            print(f"[!] replacements.txt, line {number} skipped, expected 'text: variant, variant': {line}")
            continue
        replacements.update(dict.fromkeys(keys, replacement.strip()))
    return replacements


def apply_replacements(text: str, path: Path) -> str:
    """Applies the rules in the file. A missing or unreadable file leaves the text as it is."""
    try:
        replacements = parse_replacements(path.read_text(encoding="utf-8-sig"))
    except FileNotFoundError:
        return text
    except (OSError, UnicodeDecodeError) as e:
        print(f"[!] Could not read {path}: {e}")
        return text
    if not replacements:
        return text

    # Longest first, so that "клод код" wins over "клод". One pass: a replacement is never replaced again.
    variants = "|".join(re.escape(key).replace(r"\ ", r"\s+") for key in sorted(replacements, key=len, reverse=True))
    return re.sub(rf"(?<!\w)(?:{variants})(?!\w)",
                  lambda match: replacements.get(_normalize(match[0]), match[0]), text, flags=re.IGNORECASE)


def _normalize(variant: str) -> str:
    return " ".join(variant.split()).lower()
