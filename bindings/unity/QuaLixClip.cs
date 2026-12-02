using System;
using System.Runtime.InteropServices;

namespace QuaDevTeam.QuaLix
{
    // Single-threaded clip. The owner disposes it when its QPK lease is released.
    public sealed class QuaLixClip : IDisposable
    {
#if (UNITY_IOS || UNITY_WEBGL) && !UNITY_EDITOR
        private const string Library = "__Internal";
#else
        private const string Library = "qualix_decoder";
#endif
        [StructLayout(LayoutKind.Sequential)]
        public struct ClipInfo
        {
            public uint Width, Height, FpsNum, FpsDen, Frames, KeyInterval, Color, DropBits;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct Frame
        {
            public IntPtr Pixels;
            public UIntPtr Length;
            public uint FirstRow, EndRow;
        }

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
        private static extern int qlx_open(IntPtr data, UIntPtr length, UIntPtr budget,
                                            out IntPtr decoder, out ClipInfo info);
        [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
        private static extern int qlx_decode(IntPtr decoder, uint index, out Frame frame);
        [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
        private static extern void qlx_close(IntPtr decoder);

        private GCHandle asset;
        private IntPtr decoder;
        public ClipInfo Info { get; }

        // Keep the asset immutable for the lifetime of this clip. ArraySegment
        // allows borrowing a member at a nonzero offset in a mounted package.
        public QuaLixClip(ArraySegment<byte> bytes, uint budget = 160 * 1024 * 1024)
        {
            if (bytes.Array == null || bytes.Count == 0) throw new ArgumentException("Empty QLX member");
            asset = GCHandle.Alloc(bytes.Array, GCHandleType.Pinned);
            try {
                var data = IntPtr.Add(asset.AddrOfPinnedObject(), bytes.Offset);
                if (qlx_open(data, (UIntPtr)(uint)bytes.Count, (UIntPtr)budget, out decoder, out var info) != 0)
                    throw new ArgumentException("Invalid QLX member or insufficient decoder budget");
                Info = info;
            } catch {
                asset.Free();
                throw;
            }
        }

        // Consume the pointer synchronously. Defer subsequent decode/dispose
        // until the callback returns; a queued GPU upload needs its own copy.
        public void ReadFrame(uint index, Action<Frame> consume)
        {
            if (consume == null) throw new ArgumentNullException(nameof(consume));
            if (decoder == IntPtr.Zero) throw new ObjectDisposedException(nameof(QuaLixClip));
            if (index >= Info.Frames) throw new ArgumentOutOfRangeException(nameof(index));
            if (qlx_decode(decoder, index, out var frame) != 0)
                throw new InvalidOperationException("Invalid QLX frame packet");
            try { consume(frame); }
            finally { GC.KeepAlive(this); }
        }

        ~QuaLixClip() { Release(); }

        private void Release()
        {
            if (decoder != IntPtr.Zero) { qlx_close(decoder); decoder = IntPtr.Zero; }
            if (asset.IsAllocated) asset.Free();
        }

        public void Dispose()
        {
            Release();
            GC.SuppressFinalize(this);
        }
    }
}
