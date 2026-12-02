using System;
using System.IO;
using System.Runtime.InteropServices;
using QuaDevTeam.QuaLix;

class ManagedSmoke
{
    static void Main(string[] args)
    {
        var bytes = File.ReadAllBytes(args[0]);
        var raw = File.ReadAllBytes(args[1]);
        var pack = new byte[bytes.Length + 7];
        Array.Copy(bytes, 0, pack, 7, bytes.Length);
        using var clip = new QuaLixClip(new ArraySegment<byte>(pack, 7, bytes.Length));
        var h = clip.Info;
        var size = checked((int)(4 * h.Width * h.Height));
        var dest = new byte[size];
        foreach (uint i in new uint[] {h.Frames - 1, 0, 1, h.Frames - 1})
            clip.ReadFrame(i, f => {
                if (f.Length.ToUInt64() != (ulong)size) throw new Exception("wrong frame size");
                Marshal.Copy(f.Pixels, dest, 0, size);
                if (!raw.AsSpan(checked((int)i * size), size).SequenceEqual(dest))
                    throw new Exception("frame mismatch");
            });
        Console.WriteLine("Managed P/Invoke verified QPK member offset and frame bytes");
    }
}
