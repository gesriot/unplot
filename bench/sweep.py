"""Compare presets or vary one control on the training images."""

import argparse
import csv
import os
import subprocess
from pathlib import Path
from statistics import fmean
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
PRESETS = ("auto", "smooth", "steps", "noisy", "dashed", "scan")
VALUES = {
    "color_tolerance": (36, 56, 74, 96, 128),
    "weak_threshold": (0.15, 0.22, 0.30, 0.36),
    "strong_threshold": (0.30, 0.38, 0.50, 0.65),
    "max_gap_px": (0, 6, 12, 18, 24),
    "max_gap_widths": (2, 4, 8, 12, 20),
    "end_gap_px": ("auto", 0, 8, 16, 24),
    "line_width": ("auto", 1, 2, 3, 4),
    "speck_radius": (0, 3, 5, 8, 12),
    "smooth_window": (0, 5, 9, 15, 21),
    "output": ("columns", "steps", "auto", "envelope", "simplified"),
    "tolerance": (0.08, 0.16, 0.32, 0.64),
}


def measure(binary, folder, *options):
    path = Path(folder) / "cases.csv"
    result = subprocess.run(
        [binary, "bench/data", "--worst", "0", "--csv", path, *options],
        cwd=ROOT, env={**os.environ, "UNPLOT_REAL_DIR": str(Path(folder) / "unused")},
        check=True, stdout=subprocess.PIPE, text=True,
    )
    with path.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream))
    return result.stdout.split("\nПресеты\n")[1].strip(), rows


def main():
    parser = argparse.ArgumentParser(description="Сравнение пресетов и чувствительность на bench/data")
    parser.add_argument("table", choices=("presets", "sensitivity"))
    parser.add_argument("--bin", type=Path, default=ROOT / "target/release/bench")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        if args.table == "presets":
            for preset in PRESETS:
                table, _ = measure(args.bin.resolve(), folder, "--preset", preset)
                print(f"\n{preset}\n{table}")
        else:
            print("| Параметр | Значение | Полнота, % | Ложные, % | Частей | Заполнений |")
            print("|---|---|---:|---:|---:|---:|")
            for name, values in VALUES.items():
                for value in values:
                    option = f"output=simplified={value}" if name == "tolerance" else f"{name}={value}"
                    _, rows = measure(args.bin.resolve(), folder, "--preset", "auto",
                                            "--output", "columns", "--set", option)
                    completeness = fmean(float(r["Полнота ≤ 1 px, %"]) for r in rows)
                    false_key = "Ложные > 2 px, %"
                    false_share = fmean(float(r[false_key]) for r in rows if r[false_key])
                    parts = sum(int(r["Частей"]) for r in rows)
                    fills = sum(int(r["Заполнений"]) for r in rows)
                    print(f"| {name} | {value} | {completeness:.3f} | {false_share:.3f} | "
                          f"{parts} | {fills} |", flush=True)


if __name__ == "__main__":
    main()
