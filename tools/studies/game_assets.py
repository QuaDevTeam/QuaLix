from studies.common import FF, QLX, digest, run


def make_source(name, raw, args):
    if name == "input":
        return args.width, args.height, args.fps, args.input, {"kind": "user raw", "color": args.color}
    w, h, fps, count = 640, 360, "24", 72
    if name in ("ui", "pan", "particles", "cuts"):
        run([QLX, "synth", raw, w, h, count, args.color, name])
        return w, h, fps, raw, {"kind": "qualix synth", "scene": name}
    demo = args.engine / "demo/assets"
    if name == "painted-pan":
        asset = "images/backgrounds/cafe-day.webp"
        src = demo / asset
        run(FF + ["-loop", "1", "-framerate", fps, "-i", src, "-vf",
                  f"scale=960:540,format=rgba,crop={w}:{h}:x=3*n:y=72",
                  "-frames:v", count, "-threads:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo", raw])
    else:
        asset = "video/qa-media/motion.mp4"
        src = demo / asset
        run(FF + ["-threads", "1", "-i", src, "-an", "-pix_fmt", "rgba", "-f", "rawvideo", raw])
    return w, h, fps, raw, {"kind": "QuaEngine demo", "asset": asset, "sha256": digest(src)}
