extends SceneTree

func _initialize() -> void:
    call_deferred("verify")

func verify() -> void:
    var clip = ClassDB.instantiate("QuaLixClip")
    if not clip or not clip.open(FileAccess.get_file_as_bytes("res://small.qlx"), 160 * 1024 * 1024):
        quit(1)
        return
    var h = clip.info()
    var reference := FileAccess.get_file_as_bytes("res://small.raw")
    var size: int = h.width * h.height * 4
    var texture: ImageTexture
    for i in [h.frames - 1, 0, 1, h.frames - 1]:
        var pixels: PackedByteArray = clip.decode(i)
        var expected := reference.slice(i * size, (i + 1) * size)
        if pixels != expected:
            quit(1)
            return
        if h.color == 1 and DisplayServer.get_name() != "headless":
            var image := Image.create_from_data(h.width, h.height, false, Image.FORMAT_RGBA8, pixels)
            if not texture:
                texture = ImageTexture.create_from_image(image)
            else:
                texture.update(image)
            await RenderingServer.frame_post_draw
            if texture.get_image().get_data() != expected:
                quit(1)
                return
    print("QuaLix Godot decoded reference frames, display=", DisplayServer.get_name())
    clip.close()
    quit(0)
