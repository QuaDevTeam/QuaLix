using System;
using UnityEngine;
using UnityEngine.Experimental.Rendering;

namespace QuaDevTeam.QuaLix
{
    // Call on the Unity render/main thread. PQ and HLG textures carry encoded
    // BT.2020 samples; bind the matching transfer in the presentation material.
    public sealed class QuaLixTexture : IDisposable
    {
        private readonly QuaLixClip clip;
        private readonly Action<QuaLixClip.Frame> upload;
        private bool initialized;
        public Texture2D Texture { get; private set; }
        public QuaLixClip.ClipInfo Info => clip.Info;

        public QuaLixTexture(ArraySegment<byte> asset)
        {
            clip = new QuaLixClip(asset);
            try {
                var format = Info.Color == 1 ? GraphicsFormat.R8G8B8A8_SRGB
                                             : GraphicsFormat.A2B10G10R10_UNormPack32;
                if (!SystemInfo.IsFormatSupported(format, GraphicsFormatUsage.Sample))
                    throw new NotSupportedException("QuaLix texture format unavailable on this GPU");
                Texture = new Texture2D((int)Info.Width, (int)Info.Height, format, TextureCreationFlags.None);
                upload = Upload;
            } catch {
                clip.Dispose();
                throw;
            }
        }

        public void Update(uint frame) { clip.ReadFrame(frame, upload); }

        private void Upload(QuaLixClip.Frame frame)
        {
            if (initialized && frame.FirstRow == frame.EndRow) return;
            Texture.LoadRawTextureData(frame.Pixels, checked((int)frame.Length.ToUInt64()));
            Texture.Apply(false, false);
            initialized = true;
        }

        public void Dispose()
        {
            clip.Dispose();
            if (Texture != null) UnityEngine.Object.Destroy(Texture);
            Texture = null;
        }
    }
}
