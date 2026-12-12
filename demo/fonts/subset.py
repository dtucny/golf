#!/usr/bin/env python3
"""Rebuilds the subset fonts the demo overlays use for Chinese, Japanese
and Arabic.

    demo/fonts/subset.py

The full Noto fonts are tens of megabytes, so the repository holds subsets
with only the characters the demo's strings need, plus printable ASCII. Run
this again after changing those strings. It downloads the full fonts into
demo/media/fonts-src/ (git-ignored) and needs fontTools.
"""
import pathlib
import string
import urllib.request
import xml.etree.ElementTree as ET

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

HERE = pathlib.Path(__file__).resolve().parent
DEMO = HERE.parent
CACHE = DEMO / "media" / "fonts-src"
BASE = "https://github.com/google/fonts/raw/main/ofl"
NS = "{urn:x-golf:0.1}"
XML_LANG = "{http://www.w3.org/XML/1998/namespace}lang"

# Language tag, output name, source file under BASE.
FONTS = [
    ("zh-Hans", "NotoSansSC", "notosanssc/NotoSansSC%5Bwght%5D.ttf"),
    ("ja", "NotoSansJP", "notosansjp/NotoSansJP%5Bwght%5D.ttf"),
    ("ar", "NotoSansArabic", "notosansarabic/NotoSansArabic%5Bwdth,wght%5D.ttf"),
]
WEIGHTS = [("Regular", 400), ("Bold", 700)]


def characters(lang):
    """Every character in the demo's string tables for one language."""
    found = set(string.printable) - set("\t\n\r\x0b\x0c")
    for path in sorted(DEMO.glob("*.gol")):
        for table in ET.parse(path).getroot().iter(f"{NS}strings"):
            if table.get(XML_LANG) == lang:
                for s in table.iter(f"{NS}s"):
                    found.update(s.text or "")
    return "".join(sorted(found))


def source(name, url):
    CACHE.mkdir(parents=True, exist_ok=True)
    path = CACHE / f"{name}.ttf"
    if not path.exists():
        print(f"downloading {name}")
        urllib.request.urlretrieve(f"{BASE}/{url}", path)
    return path


for lang, name, url in FONTS:
    text = characters(lang)
    for style, weight in WEIGHTS:
        font = TTFont(source(name, url))
        axes = {axis.axisTag: axis.defaultValue for axis in font["fvar"].axes}
        axes["wght"] = weight
        font = instancer.instantiateVariableFont(font, axes)
        options = subset.Options(layout_features=["*"], name_IDs=["*"], notdef_outline=True)
        subsetter = subset.Subsetter(options)
        subsetter.populate(text=text)
        subsetter.subset(font)
        out = HERE / f"{name}-{style}.subset.ttf"
        font.save(out)
        print(f"{out.name}: {len(text)} characters, {out.stat().st_size} bytes")
