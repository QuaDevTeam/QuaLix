import math

import numpy as np

LUMA_709 = np.array([0.2126, 0.7152, 0.0722])
LUMA_2020 = np.array([0.2627, 0.6780, 0.0593])
SRGB_TO_XYZ = np.array([[0.4123907993, 0.3575843394, 0.1804807884],
                        [0.2126390059, 0.7151686788, 0.0721923153],
                        [0.0193308187, 0.1191947798, 0.9505321522]])
RGB_LMS = np.array([[1688, 2146, 262], [683, 2951, 462], [99, 309, 3688]]) / 4096
# Includes the 0.5 scale on Ct prescribed by BT.2124.
LMS_ITP = np.array([[2048, 2048, 0], [3305, -6806.5, 3501.5], [17933, -17390, -543]]) / 4096
COLORS = {"srgb8": 1, "pq10": 2, "hlg10": 3}
M1, M2 = 2610 / 16384, 2523 / 32
C1, C2, C3 = 3424 / 4096, 2413 / 128, 2392 / 128


def pq_nits(code):
    value = code ** (1 / M2)
    return 10000 * (np.maximum(value - C1, 0) / (C2 - C3 * value)) ** (1 / M1)


def itp_from_nits(rgb):
    linear_lms = rgb @ RGB_LMS.T
    value = (linear_lms / 10000) ** M1
    nonlinear_lms = ((C1 + C2 * value) / (1 + C3 * value)) ** M2
    return nonlinear_lms @ LMS_ITP.T


def channels(packed, hdr):
    if not hdr:
        return packed[..., :3], packed[..., 3]
    word = packed.view("<u4")[..., 0]
    rgb = np.stack([(word >> shift) & 1023 for shift in (0, 10, 20)], axis=-1)
    return rgb, word >> 30


class Display:
    def __init__(self, color, hlg_peak, hdr_white):
        self.color = color
        self.hdr = color != "srgb8"
        self.peak = hlg_peak
        self.gamma = 1.2 + 0.42 * math.log10(hlg_peak / 1000)
        self.white = hdr_white
        codes = np.arange(1024 if self.hdr else 256) / (1023 if self.hdr else 255)
        if color == "pq10":
            self.lookup = pq_nits(codes)
        elif color == "hlg10":
            self.lookup = np.where(
                codes <= 0.5, codes**2 / 3, (np.exp((codes - 0.55991073) / 0.17883277) + 0.28466892) / 12
            )
        else:
            self.lookup = np.where(codes <= 0.04045, codes / 12.92, ((codes + 0.055) / 1.055) ** 2.4)

    def light(self, packed, white):
        rgb, a = channels(packed, self.hdr)
        alpha = a[..., None] / (3 if self.hdr else 255)
        linear = self.lookup[rgb]
        if self.color == "srgb8":
            return linear * alpha + float(white) * (1 - alpha)
        if self.color == "hlg10":
            neutral = (self.white / self.peak) ** (1 / self.gamma) if white else 0
            return linear * alpha + neutral * (1 - alpha)
        return linear * alpha + (self.white if white else 0) * (1 - alpha)

    def appearance(self, linear):
        if self.color == "srgb8":
            code = np.where(linear <= 0.0031308, 12.92 * linear, 1.055 * linear ** (1 / 2.4) - 0.055)
            return code @ LUMA_709, None
        if self.color == "hlg10":
            linear = linear * (self.peak * (linear @ LUMA_2020) ** (self.gamma - 1))[..., None]
        itp = itp_from_nits(linear)
        return itp[..., 0], itp
