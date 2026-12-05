"""Render reproducible charts and their pixel-space polylines."""
import argparse
import json
import math
from datetime import datetime, timezone
from pathlib import Path

import matplotlib
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

matplotlib.use("Agg")
from matplotlib.backends.backend_agg import FigureCanvasAgg
from matplotlib.figure import Figure
from matplotlib.ticker import FuncFormatter

FAMILIES = ("smooth", "step", "noisy", "spiky", "monotone", "polyline")
COLORS = (*matplotlib.color_sequences["tab10"], (0, 0, 0), (.12, .18, .23), (.2, .09, .1))


def signal(family, rng, span):
    """Return explicit vertices in normalized axis coordinates."""
    if family == "step":
        n = rng.integers(10, min(300, int(span / 2)) + 1)
        narrow = rng.random(n) < .22
        narrow[0], narrow[-1] = True, False
        widths = rng.uniform(1, 3, n)
        wide = rng.uniform(.4, 3, (~narrow).sum())
        widths[~narrow] = wide * ((span - widths[narrow].sum()) / wide.sum())
        edges = np.r_[0, np.cumsum(widths)] / span
        x = np.repeat(edges, 2)[1:-1]
        y = np.repeat(rng.uniform(-1, 1, n), 2)
    elif family == "spiky":
        peaks = np.sort(rng.choice(np.arange(12, int(span) - 12, 12), rng.integers(3, 12), replace=False))
        half_width = rng.uniform(.7, 4, len(peaks))
        x = np.r_[0, np.column_stack((peaks - half_width, peaks, peaks + half_width)).ravel() / span, 1]
        y = .14 * np.sin(7 * x)
        y[2:-1:3] += rng.uniform(.5, 1.5, len(peaks)) * rng.choice([-1, 1], len(peaks))
    else:
        count = {"smooth": max(64, int(span / 8)), "noisy": math.ceil(span * 3),
                 "monotone": max(48, int(span / 10)), "polyline": rng.integers(5, 17)}[family]
        x = np.linspace(0, 1, count)
        if family == "smooth":
            y = rng.uniform(-1, 1) * x
            for _ in range(rng.integers(2, 5)):
                y += rng.uniform(.3, 1) * np.sin(rng.uniform(3, 19) * x + rng.uniform(0, 6))
        elif family == "noisy":
            y = .35 * np.sin(9 * x) + rng.normal(0, rng.uniform(.07, .25), count)
        elif family == "monotone":
            k = rng.uniform(2, 7)
            y = (np.expm1(k * x), np.log1p(k * x), 1 / (1 + np.exp(-k * (2 * x - 1))))[rng.integers(3)]
        else:
            x[1:-1] = np.sort(rng.uniform(.01, .99, count - 2))
            y = rng.uniform(-1, 1, count)
    return x, .06 + .88 * (y - y.min()) / np.ptp(y)


def sparse_signal(family, rng, span, base):
    # Separated event centers leave long stretches of the baseline visible.
    count = int(rng.integers(0, 4))
    x, y = [0.], [base]
    for k in range(count):
        center = (k + rng.uniform(.25, .75)) / count
        half = min(rng.uniform(1, 9) / span, .1 / count)
        level = rng.uniform(.04, .38) if base > .5 else rng.uniform(.62, .96)
        left, right = center - half, center + half
        if family == "step":
            x.extend([left, left, right, right])
            y.extend([base, level, level, base])
        else:
            x.extend([left, center, right])
            y.extend([base, level, base])
    return np.array([*x, 1.]), np.array([*y, base])


def area_resize(image, size):
    # Integrate piecewise-constant source pixels between destination cell edges.
    values = np.asarray(image).astype(float)
    for axis, length in enumerate(reversed(size)):
        rows = values.swapaxes(0, axis)
        edges = np.linspace(0, len(rows), length + 1)
        idx = edges.astype(int)
        integral = np.concatenate((np.zeros_like(rows[:1]), rows.cumsum(axis=0)))
        samples = integral[idx] + (edges - idx)[:, None, None] * rows[np.minimum(idx, len(rows) - 1)]
        values = (np.diff(samples, axis=0) * (length / len(rows))).swapaxes(0, axis)
    return Image.fromarray(np.rint(values).astype(np.uint8))


def distort(image, kind, rng, tags):
    """Return the raster and the forward affine map in pixel-edge coordinates."""
    matrix = np.eye(2)
    offset = np.zeros(2)
    if kind == "downscale":
        factor = round(rng.uniform(.5, .9), 3)
        size = tuple(round(s * factor) for s in image.size)
        matrix = np.diag(np.array(size) / image.size)
        image = area_resize(image, size)
        tags.append(f"downscale-{factor:g}")
    elif kind == "rotate":
        angle = round(rng.uniform(.2, 2) * rng.choice([-1, 1]), 3)
        a = math.radians(angle)
        matrix = np.array([[math.cos(a), math.sin(a)], [-math.sin(a), math.cos(a)]])
        center = np.array(image.size) / 2
        offset = center - matrix @ center
        image = image.rotate(angle, Image.Resampling.BILINEAR, fillcolor="white")
        tags.append(f"rotate-{angle:g}")
    elif kind == "blur":
        sigma = round(rng.uniform(.3, 1), 2)
        image = image.filter(ImageFilter.GaussianBlur(sigma))
        tags.append(f"blur-{sigma:g}")
    elif kind == "noise":
        sigma = round(rng.uniform(2, 8), 2)
        noise = rng.normal(0, sigma, (image.height, image.width, 1))
        image = Image.fromarray(np.clip(np.rint(np.asarray(image) + noise), 0, 255).astype(np.uint8))
        tags.append(f"noise-{sigma:g}")
    return image, matrix, offset


def feature(seed, index, kind):
    # One independently chosen member of each block of eight per family.
    block, slot = divmod((index - 1) // len(FAMILIES), 8)
    rng = np.random.default_rng([seed, (index - 1) % len(FAMILIES), block, kind])
    return rng if slot == rng.integers(8) else None


def clip_part(points, coords, lo, hi):
    ends = np.column_stack([np.interp([lo, hi], coords, axis) for axis in points.T])
    return np.vstack((ends[0], points[np.searchsorted(coords, lo, side="right"):
                                      np.searchsorted(coords, hi, side="left")], ends[1]))


def dashed_parts(points, lengths, scale=(1., 1.)):
    distances = np.r_[0., np.cumsum(np.linalg.norm(np.diff(points, axis=0) / scale, axis=1))]
    start, k = 0., 0
    while start < distances[-1]:
        end = min(start + lengths[k], distances[-1])
        if k % 2 == 0:
            yield clip_part(points, distances, start, end)
        start, k = end, (k + 1) % len(lengths)


def add_specks(image, parts, bounds, width, rgb, rng):
    segments = np.concatenate([np.stack((p[:-1], p[1:]), axis=1) for p in parts])
    a = segments[:, 0]
    delta = segments[:, 1] - a
    squared = np.maximum((delta * delta).sum(axis=1), 1e-12)
    left, bottom, right, top = bounds
    draw = ImageDraw.Draw(image)
    for _ in range(rng.integers(5, 31)):
        size = int(rng.integers(1, 5))
        while True:
            x = int(rng.integers(math.ceil(left + 2), math.floor(right - size - 1)))
            y = int(rng.integers(math.ceil(image.height - top + 2), math.floor(image.height - bottom - size - 1)))
            center = np.array([x + size / 2, image.height - y - size / 2])
            u = np.clip(((center - a) * delta).sum(axis=1) / squared, 0, 1)
            distance = np.linalg.norm(center - a - u[:, None] * delta, axis=1).min()
            if distance > max(3 * width, width + 2) + size / math.sqrt(2) + 1:
                break
        draw.rectangle((x, y, x + size - 1, y + size - 1), fill=tuple(map(int, rgb)))


HARD_CASES = ("label", "key", "separate", "one-crossing", "many-crossings")


def add_obstacle(ax, points, case, rgb, linewidth, aa, font, rng):
    """Construct the obstacle in display space, before the common raster distortion."""
    left, bottom, right, top = ax.bbox.extents
    xs, starts, counts = np.unique(points[:, 0], return_index=True, return_counts=True)
    first, last = points[starts, 1], points[starts + counts - 1, 1]

    def height(x):
        k = np.searchsorted(xs, x).clip(1, len(xs) - 1)
        return last[k - 1] + (first[k] - last[k - 1]) * (x - xs[k - 1]) / (xs[k] - xs[k - 1])

    if case in ("label", "key"):
        x = rng.uniform(.18, .68)
        y = (height(left + x * (right - left)) - bottom + rng.uniform(-12, 12)) / (top - bottom)
        if case == "label":
            ax.text(x, np.clip(y, .04, .94), "Участок 2", color=rgb / 255, fontsize=font,
                    transform=ax.transAxes, clip_on=True)
        else:
            ax.legend(loc="center left", bbox_to_anchor=(x, np.clip(y, .12, .88)), fontsize=font)
        return

    # At a vertical edge the other curve must clear both ends. Between knots
    # both lines are straight, so a change of side gives exactly one crossing.
    knots = np.union1d(xs, np.linspace(xs[0], xs[-1], 41))
    lower = height(knots)
    upper = lower.copy()
    ids = np.searchsorted(knots, xs)
    lower[ids], upper[ids] = np.minimum(first, last), np.maximum(first, last)
    u = (knots - knots[0]) / (knots[-1] - knots[0])
    n = {"separate": 0, "one-crossing": 1, "many-crossings": 3}[case]
    breaks = (np.arange(n) + rng.uniform(.35, .65, n)) / max(1, n)
    side = rng.choice([-1, 1]) * (-1) ** np.searchsorted(breaks, u)
    gap = (top - bottom) * (.08 + .045 * np.sin(8 * u + rng.uniform(0, 6)))
    other = np.where(side > 0, upper + gap, lower - gap)
    x, y = ax.transData.inverted().transform(np.column_stack((knots, other))).T
    ax.plot(x, y, color=rgb / 255, linewidth=linewidth, snap=False, antialiased=aa,
            solid_capstyle="butt", solid_joinstyle="round")


def generate(out, seed, index, hard=False):
    sequence = np.random.SeedSequence([seed, index])
    rng = np.random.default_rng(sequence)
    grid_seed, sparse_seed, neutral_seed = sequence.spawn(3)
    family = FAMILIES[(index - 1) % len(FAMILIES)]
    case = None
    if hard:
        family = ("smooth", "step", "spiky")[(index - 1) % 3]
        case = HARD_CASES[((index - 1) // 3) % len(HARD_CASES)]
    width = int(rng.integers(500, 961 if hard else 1801))
    height = round(width * rng.uniform(.45, .8))
    dpi = int(rng.integers(72, 201))
    fig = Figure(figsize=np.nextafter(np.array([width, height]) / dpi, np.inf), dpi=dpi)
    FigureCanvasAgg(fig)
    ax = fig.subplots()
    fig.subplots_adjust(left=max(.09, 58 / width), right=.965,
                        bottom=max(.12, 43 / height), top=min(.91, 1 - 28 / height))
    tags = []
    x_format = rng.choice(["number", "time", "datetime"], p=[.55, .25, .2])
    x0 = {"number": -12, "time": 42480, "datetime": 1764547200}[x_format]
    dx = {"number": 125, "time": 270, "datetime": 4 * 86400}[x_format]
    ax.set_xlim(x0, x0 + dx)
    if x_format != "number":
        tags.append(x_format + "-x")
        fmt = "%H:%M:%S" if x_format == "time" else "%d.%m %H:%M"
        tick_step = 60 if x_format == "time" else 86400
        ax.set_xticks(x0 + np.arange(4) * tick_step + tick_step // 2)
        ax.xaxis.set_major_formatter(FuncFormatter(lambda x, _: datetime.fromtimestamp(x, timezone.utc).strftime(fmt)))
    log_y = rng.random() < .25
    if log_y:
        tags.append("log-y")
        ax.set_yscale("log")
        ax.set_ylim(.6, 180)
    else:
        ax.set_ylim(-1.2, 5.4)
    span = ax.bbox.width * .98
    x, y = signal(family, rng, span)
    low, high = ax.get_ylim()
    sparse_rng = np.random.default_rng(sparse_seed)
    if family in ("step", "spiky") and sparse_rng.random() < .25:
        tags.append("sparse")
        base = sparse_rng.uniform(.15, .8)
        if sparse_rng.random() < .7:
            ticks = [v for v in ax.get_yticks() if low < v < high]
            if ticks:
                value = 0. if 0. in ticks else sparse_rng.choice(ticks)
                base = (math.log(value / low) / math.log(high / low) if log_y
                        else (value - low) / (high - low))
        x, y = sparse_signal(family, sparse_rng, span, base)
    if hard:
        y = .15 + .7 * y
    x = x0 + (.01 + .98 * x) * dx
    y = low * (high / low) ** y if log_y else low + y * (high - low)
    rgb = np.rint(np.array(COLORS[rng.integers(len(COLORS))]) * 255).astype(int)
    neutral_rng = np.random.default_rng(neutral_seed)
    if neutral_rng.random() < .15:
        rgb = np.array([(127, 127, 127), (100, 100, 120), (153, 153, 153)][neutral_rng.integers(3)])
        tags.append("neutral")
    line_width = rng.uniform(.5, 3)
    aa = rng.random() >= .2
    if not aa:
        tags.append("aa-off")
    grid = rng.choice(["none", "solid", "dotted"])
    if grid != "none":
        grid_rng = np.random.default_rng(grid_seed)
        colors = [("#d8d8d8", None), ("#b0b0b0", "gray"), ("#808080", "dark"), ("#c6dbef", "tint")]
        color, shade = colors[grid_rng.integers(len(colors))]
        if shade == "dark" and grid_rng.random() < .65:
            grid = "dotted"
        tags.append("grid-" + grid)
        if shade:
            tags.append("grid-" + shade)
        ax.grid(color=color, linewidth=grid_rng.uniform(.5, 1.2) * 72 / dpi, linestyle=grid)
    ax.set_axisbelow(True)
    points = ax.transData.transform(np.column_stack((x, y)))
    parts = [points]
    break_rng = feature(seed, index, 5)
    if break_rng is not None:
        fraction = break_rng.uniform(.05, .2)
        start = break_rng.uniform(.08, .92 - fraction)
        coords = points[:, 0]
        left, right = coords[[0, -1]]
        parts = [clip_part(points, coords, left, left + start * (right - left)),
                 clip_part(points, coords, left + (start + fraction) * (right - left), right)]
        tags.append("break")
    dash_rng = feature(seed, index, 4)
    pattern = None
    strokes = parts
    if dash_rng is not None:
        style = dash_rng.choice(["dashed", "dashdot", "dotted", "custom"])
        pattern = {"dashed": [3.7, 1.6], "dashdot": [6.4, 1.6, 1., 1.6],
                   "dotted": [1., 1.65], "custom": [dash_rng.uniform(2, 7), dash_rng.uniform(1, 4)]}[style]
        pattern = [v * line_width for v in pattern]
        strokes = [stroke for part in parts for stroke in dashed_parts(part, pattern)]
        tags.append("dash-" + style)
    if pattern is not None or break_rng is not None:
        # The painter and the reference use the same clipped display-space segments.
        joined = np.concatenate([np.vstack((stroke, [np.nan, np.nan])) for stroke in strokes])
        x, y = ax.transData.inverted().transform(joined).T
    ax.plot(x, y, color=rgb / 255, linewidth=line_width * 72 / dpi, snap=False,
            antialiased=aa, solid_capstyle="butt", solid_joinstyle="round", label="Измерение")
    font = 11 * 72 / dpi
    ax.set_title("Результаты измерений", fontsize=font * 1.24, pad=4 * 72 / dpi)
    ax.set_xlabel("Координата" if x_format == "number" else "Время", fontsize=font)
    ax.set_ylabel("Значение", fontsize=font)
    ax.tick_params(which="both", labelsize=font * .86, length=3 * 72 / dpi, pad=2 * 72 / dpi)
    for spine in ax.spines.values():
        spine.set_linewidth(1 * 72 / dpi)
    label = rng.choice(["none", "legend", "text"], p=[.68, .17, .15])
    if hard:
        label = "hard-" + case
        add_obstacle(ax, points, case, rgb, line_width * 72 / dpi, aa, font,
                     np.random.default_rng([seed, index, 18]))
    elif label == "legend":
        ax.legend(loc="upper right", fontsize=font)
    elif label == "text":
        ax.text(.25, .62, "Участок 2", color=rgb / 255, transform=ax.transAxes, fontsize=font)
    if label != "none":
        tags.append(label)
    fig.canvas.draw()
    image = Image.fromarray(np.asarray(fig.canvas.buffer_rgba())).convert("RGB")
    if image.size != (width, height):
        raise ValueError(f"Неверный размер холста: {image.size}")

    speck_rng = feature(seed, index, 6)
    if speck_rng is not None:
        add_specks(image, parts, ax.bbox.extents, line_width, rgb, speck_rng)
        tags.append("specks")

    kind = rng.choice(["clean", "jpeg", "downscale", "blur", "noise", "rotate"], p=[.4, .12, .12, .12, .12, .12])
    image, matrix, offset = distort(image, kind, rng, tags)

    def pixels(display):
        top_left = np.asarray(display) * [1, -1] + [0, height]
        return (top_left @ matrix.T + offset).tolist()

    def at(x_value, y_value):
        return pixels(ax.transData.transform([x_value, y_value]))

    xt = [float(t) for t in ax.get_xticks() if x0 <= t <= x0 + dx]
    yt = [float(t) for t in ax.get_yticks() if low <= t <= high]
    # Inset from the spine centers. Blur or resampling can still bring ink inside.
    l, b, r, t = ax.bbox.extents + [1, 1, -1, -1]
    name = f"{index:04d}"
    suffix = ".jpg" if kind == "jpeg" else ".png"
    options = {}
    if kind == "jpeg":
        quality = int(rng.integers(30, 96))
        tags.append(f"jpeg-{quality}")
        options["quality"] = quality
    truth = {
        "format": 1, "image": name + suffix, "size": list(image.size), "family": family, "tags": tags,
        "line": {"color": rgb.tolist(), "width": line_width * math.sqrt(np.linalg.det(matrix))},
        "calibration": {
            "origin": {"px": at(xt[0], yt[0]), "x": xt[0], "y": yt[0]},
            "x_max": {"px": at(xt[-1], yt[0]), "x": xt[-1]},
            "y_max": {"px": at(xt[0], yt[-1]), "y": yt[-1]},
            "x_axis": {"scale": "linear", "format": x_format},
            "y_axis": {"scale": "log" if log_y else "linear", "format": "number"},
        },
        "area": pixels([[l, t], [r, t], [r, b], [l, b]]),
        "curve": [pixels(part) for part in parts],
        "tolerance": 0.0, "params": {"seed": seed, "index": index, "dpi": dpi},
    }
    if pattern is not None:
        truth["dash"] = {"lengths": pattern, "scale": np.linalg.norm(matrix, axis=0).tolist()}
    image.save(out / truth["image"], **options)
    (out / (name + ".json")).write_text(json.dumps(truth, separators=(",", ":"), allow_nan=False) + "\n", encoding="utf-8")
    fig.clear()


def main():
    parser = argparse.ArgumentParser(description="Набор графиков с пиксельными эталонами")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--count", type=int)
    parser.add_argument("--seed", type=int)
    parser.add_argument("--check", action="store_true", help="проверить существующий набор")
    parser.add_argument("--hard", action="store_true", help="добавить помехи цвета целевой линии")
    args = parser.parse_args()
    if args.out is None:
        args.out = Path(__file__).resolve().parent / ("hard" if args.hard else "data")
    if args.count is None:
        args.count = 120 if args.hard else 240
    if args.seed is None:
        args.seed = 18 if args.hard else 1
    if args.check:
        from check import check
        check(args.out)
    else:
        if args.count < 1 or args.seed < 0:
            parser.error("Количество должно быть положительным, зерно – неотрицательным")
        args.out.mkdir(parents=True, exist_ok=True)
        matplotlib.rcParams["path.simplify"] = False
        for index in range(1, args.count + 1):
            generate(args.out, args.seed, index, args.hard)
        print(f"Записано графиков: {args.count}")


if __name__ == "__main__":
    main()
