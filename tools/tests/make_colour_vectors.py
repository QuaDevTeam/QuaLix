#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["colour-science==0.4.7"]
# ///
"""Regenerate the independent D65 and BT.2100 mastering reference table on stdout."""

import csv
import sys

import colour
import numpy as np


def main():
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "profile",
            "patch",
            "r",
            "g",
            "b",
            "a",
            "white",
            "linear_r",
            "linear_g",
            "linear_b",
            "axis1",
            "axis2",
            "axis3",
        ]
    )
    srgb = colour.RGB_COLOURSPACES["sRGB"]
    matrix = colour.models.normalised_primary_matrix(srgb.primaries, srgb.whitepoint)
    for profile in ("srgb8", "pq10", "hlg10"):
        sdr = profile == "srgb8"
        maximum, opaque = (255, 255) if sdr else (1023, 3)
        cases = [
            (name, *(v * maximum for v in channels), opaque)
            for name, channels in (
                ("black", (0, 0, 0)),
                ("white", (1, 1, 1)),
                ("red", (1, 0, 0)),
                ("green", (0, 1, 0)),
                ("blue", (0, 0, 1)),
                ("cyan", (0, 1, 1)),
                ("magenta", (1, 0, 1)),
                ("yellow", (1, 1, 0)),
            )
        ]
        codes = (
            [1, 10, 11, 16, 128, 235, 254]
            if sdr
            else [1, 63, 64, 65, 511, 512, 520, 594, 767, 769, 923, 939, 940, 941, 1022]
        )
        cases += [(f"gray-{v}", v, v, v, opaque) for v in codes]
        mixture = (201, 53, 112) if sdr else (803, 215, 449)
        cases += [
            (f"mixed-a{a}", *mixture, a) for a in ((0, 1, 85, 128, 170, 254, 255) if sdr else range(4))
        ]
        for name, r, g, b, a in cases:
            code = np.array([r, g, b]) / maximum
            if sdr:
                light, background = colour.models.eotf_sRGB(code), 1
            elif profile == "pq10":
                light, background = colour.models.eotf_ST2084(code), 203
            else:
                light = colour.models.oetf_inverse_BT2100_HLG(code)
                background = colour.models.ootf_inverse_BT2100_HLG(np.full(3, 203.0), L_W=1000)[0]
            for white in (0, 1):
                composed = light * (a / opaque) + background * white * (1 - a / opaque)
                if sdr:
                    axes = colour.XYZ_to_Lab(matrix @ composed, srgb.whitepoint)
                else:
                    nits = (
                        colour.models.ootf_BT2100_HLG(composed, L_W=1000)
                        if profile == "hlg10"
                        else composed
                    )
                    ictcp = colour.RGB_to_ICtCp(nits, method="ITU-R BT.2100-2 PQ")
                    axes = ictcp * np.array([720, 360, 720])
                writer.writerow(
                    [profile, name, r, g, b, a, white, *(f"{v:.12g}" for v in (*composed, *axes))]
                )


if __name__ == "__main__":
    main()
