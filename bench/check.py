"""Measure the rasterized line center against the saved pixel geometry."""
import json
import math

import numpy as np
from PIL import Image


def errors(image, truth):
    height, width = image.shape[:2]
    crossings = np.zeros(width, dtype=int)
    expected = np.full(width, np.nan)
    parts = truth["curve"]
    if dash := truth.get("dash"):
        from gen import dashed_parts
        parts = (stroke for part in parts for stroke in
                 dashed_parts(np.asarray(part), dash["lengths"], dash["scale"]))
    for part in parts:
        for (x1, y1), (x2, y2) in zip(part, part[1:]):
            if x1 > x2:
                x1, x2, y1, y2 = x2, x1, y2, y1
            start = max(0, math.ceil(x1 - .5))
            stop = min(width, math.floor(x2 - .5) + 1)
            crossings[start:stop] += 1
            if x1 == x2 or abs(y2 - y1) >= .3 * (x2 - x1):
                continue
            start = max(start, math.ceil(x1 + 3 - .5))
            stop = min(stop, math.floor(x2 - 3 - .5) + 1)
            if start < stop:
                expected[start:stop] = y1 + (np.arange(start, stop) + .5 - x1) * (y2 - y1) / (x2 - x1)
    xs = np.flatnonzero((crossings == 1) & np.isfinite(expected))
    if not len(xs):
        return np.empty(0)
    ys = expected[xs]
    radius = truth["line"]["width"] + 2
    reach = math.ceil(radius)
    rows = np.floor(ys).astype(int)[:, None] + np.arange(-reach, reach + 1)
    valid = (rows >= 0) & (rows < height) & (np.abs(rows + .5 - ys[:, None]) <= radius)
    ink = 255. - np.array(truth["line"]["color"])
    pixels = image[np.clip(rows, 0, height - 1), xs[:, None]]
    alpha = np.clip(((255. - pixels) @ ink) / (ink @ ink), 0, 1) * valid
    mass = alpha.sum(axis=1)
    if np.any(mass == 0):
        raise ValueError(f"Линия отсутствует в столбце {xs[np.flatnonzero(mass == 0)[0]]}")
    centers = (alpha * (rows + .5)).sum(axis=1) / mass
    return np.abs(centers - ys)


def check(folder):
    files = sorted(folder.glob("*.json"))
    if not files:
        raise SystemExit(f"Нет эталонов в {folder}")
    totals = {key: [] for key in ("clean", "downscale", "rotate")}
    for path in files:
        try:
            truth = json.loads(path.read_text(encoding="utf-8"))
            with Image.open(path.parent / truth["image"]) as image:
                if list(image.size) != truth["size"]:
                    raise ValueError("Размер изображения расходится с эталоном")
                tags = truth["tags"]
                if any(t in ("aa-off", "legend", "text") or t.startswith(("jpeg-", "noise-", "blur-")) for t in tags):
                    continue
                group = next((t.split("-")[0] for t in tags if t.startswith(("downscale-", "rotate-"))), "clean")
                values = errors(np.asarray(image.convert("RGB")), truth)
                if values.size:
                    totals[group].append(values)
        except (ValueError, KeyError, OSError) as exc:
            raise SystemExit(f"{path}: {exc}") from exc
    passed = True
    print("Группа | Картинок с измерениями | Столбцов | Средняя абсолютная ошибка, px")
    for key, batches in totals.items():
        if not batches:
            print(f"{key} | 0 | 0 | –")
            continue
        values = np.concatenate(batches)
        print(f"{key} | {len(batches)} | {len(values)} | {values.mean():.6f}")
        passed &= values.mean() < (.05 if key == "clean" else .1)
    if not passed or not any(totals.values()):
        raise SystemExit("Самопроверка не пройдена")
