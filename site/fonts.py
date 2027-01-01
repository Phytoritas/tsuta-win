"""Cuts the web fonts of the page down to the characters it uses.

    pip install fonttools brotli
    python site/fonts.py

Run it again when site/words or site/data bring a new character. site/build.mjs
names the characters that are missing. The originals come from the Google Fonts
repository and are kept in the temporary folder. All of them are under the SIL
Open Font License, and the licence texts are written beside the fonts.
"""

import json
import pathlib
import tempfile
import urllib.parse
import urllib.request

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

SITE = pathlib.Path(__file__).resolve().parent
OUT = SITE / "src" / "fonts"
ORIGINALS = pathlib.Path(tempfile.gettempdir()) / "tsuta-win-fonts"
SOURCE = "https://raw.githubusercontent.com/google/fonts/main/ofl/"

LATIN = "".join(map(chr, range(0x20, 0x7F))) + "\u00a0\u00a9\u00b0\u00b1\u00b5\u00b7\u00d7–—‘’“”…"
# Words a new measurement may bring, so that fresh data needs no new fonts.
MACHINE = (
    "프로세서 메모리 드라이브 버전 코어 스레드 노트북 데스크톱 전원 연결 배터리 저장 장치 디스크 내장 외장 램 "
    "인텔 라이젠 빌드 측정 시험 파일 폴더 중앙값 평균 초 밀리초 분 회 번 개 약 이상 이하 새로 잰 값"
)


def original(path):
    file = ORIGINALS / path.replace("/", "-")
    if not file.exists():
        ORIGINALS.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(SOURCE + urllib.parse.quote(path)) as answer:
            file.write_bytes(answer.read())
    return file


def texts(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for part in value.values():
            yield from texts(part)
    elif isinstance(value, list):
        for part in value:
            yield from texts(part)


def cut(path, name, characters, axes=None):
    font = TTFont(original(path), recalcTimestamp=False)
    options = subset.Options()
    options.layout_features = ["kern", "liga", "mark", "mkmk", "ccmp", "locl", "lnum", "tnum", "pnum"]
    options.flavor = "woff2"
    options.name_IDs = [0, 1, 2, 13, 14]
    options.notdef_outline = True
    cutter = subset.Subsetter(options)
    cutter.populate(text="".join(sorted(characters)))
    cutter.subset(font)
    if axes:
        font = instancer.instantiateVariableFont(font, axes)
    subset.save_font(font, str(OUT / name), options)
    print(f"{(OUT / name).stat().st_size:7} {name}")


def hangul(characters):
    return {c for c in characters if "\uac00" <= c <= "\ud7a3"}


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    english = json.loads((SITE / "words" / "en.json").read_text("utf-8"))
    korean = json.loads((SITE / "words" / "ko.json").read_text("utf-8"))
    data = json.loads((SITE / "data" / "benchmarks.json").read_text("utf-8"))

    headings = [
        korean["versions"]["title"], korean["memory"]["title"], *korean["memory"]["tasks"].values(),
        korean["winPlate"]["title"], korean["chapter"]["title"], korean["speed"]["win"]["title"],
        *(feature["title"] for feature in korean["winFeatures"]),
        korean["hero"]["title"], korean["plate"]["title"], korean["small"]["title"], korean["speed"]["title"],
        korean["download"]["title"], korean["privacy"]["title"], korean["footer"]["name"], korean["missing"]["title"],
        korean["download"]["installer"]["name"], korean["download"]["portable"]["name"],
        *(feature["title"] for feature in korean["features"]),
        *(thing["name"] for thing in korean["small"]["list"]),
        *(thing["name"] for thing in korean["extras"]),
        *korean["speed"]["tasks"].values(),
        "초 밀리초 분 배",
    ]
    switch = hangul("".join(texts(english)))
    page = hangul("".join(texts([korean, data])) + MACHINE + "년월일") - switch

    cut("youngserif/YoungSerif-Regular.ttf", "young-serif.woff2", LATIN)
    cut("songmyung/SongMyung-Regular.ttf", "song-myung.woff2", hangul("".join(headings)))
    cut("alegreyasans/AlegreyaSans-Medium.ttf", "alegreya-sans-500.woff2", LATIN)
    cut("alegreyasans/AlegreyaSans-Bold.ttf", "alegreya-sans-700.woff2", LATIN)
    cut("astasans/AstaSans[wght].ttf", "asta-sans.woff2", page | set(LATIN), {"wght": (400, 700)})
    cut("astasans/AstaSans[wght].ttf", "asta-sans-switch.woff2", switch, {"wght": (400, 700)})
    cut("courierprime/CourierPrime-Regular.ttf", "courier-prime.woff2", LATIN)
    cut("shipporimincho/ShipporiMincho-Bold.ttf", "shippori-mincho.woff2", "蔦")

    for family in ("youngserif", "songmyung", "alegreyasans", "astasans", "courierprime", "shipporimincho"):
        (OUT / f"OFL-{family}.txt").write_bytes(original(f"{family}/OFL.txt").read_bytes())
    known = {
        "text": "".join(sorted(page | switch | set(LATIN) | {"蔦"})),
        "headings": "".join(sorted(hangul("".join(headings)) | set(LATIN))),
    }
    (OUT / "characters.json").write_text(json.dumps(known, ensure_ascii=False, indent=2) + "\n", "utf-8", newline="\n")


if __name__ == "__main__":
    main()
