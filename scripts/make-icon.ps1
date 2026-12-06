# Turn the logo PNG into the app's Windows icon (crates\app\assets\duman.ico).
#   .\scripts\make-icon.ps1                      # from duman.png
#   .\scripts\make-icon.ps1 -Source other.png
# The logo is cropped to its artwork, centered on a square and stored at the
# sizes Windows asks for. A PNG with transparency keeps its own alpha; an
# opaque one has its light background made transparent (edge pixels keep
# partial alpha so rounded corners stay smooth).
param([string]$Source = 'duman.png')
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

$drawing = if ($PSVersionTable.PSEdition -eq 'Core') {
    # Newer .NET splits GDI+ across more assemblies; take whichever exist.
    'System.Drawing.Common', 'System.Drawing.Primitives', 'System.Runtime.InteropServices',
    'System.Private.Windows.GdiPlus', 'System.Private.Windows.Core' | Where-Object {
        try { [void][Reflection.Assembly]::Load($_); $true } catch { $false }
    }
} else { 'System.Drawing' }
Add-Type -ReferencedAssemblies $drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

public static class IconMaker {
    // Pixels at least this light (on every channel) count as background.
    const int Light = 235;

    public static void Make(string source, string output, int[] sizes) {
        using (var src = new Bitmap(source))
        using (var square = Square(src)) {
            var images = new byte[sizes.Length][];
            for (int i = 0; i < sizes.Length; i++) images[i] = Png(square, sizes[i]);
            using (var f = new BinaryWriter(File.Create(output))) {
                f.Write((short)0); f.Write((short)1); f.Write((short)sizes.Length);
                int offset = 6 + 16 * sizes.Length;
                for (int i = 0; i < sizes.Length; i++) {
                    int s = sizes[i];
                    f.Write((byte)(s >= 256 ? 0 : s)); f.Write((byte)(s >= 256 ? 0 : s));
                    f.Write((byte)0); f.Write((byte)0);
                    f.Write((short)1); f.Write((short)32);
                    f.Write(images[i].Length); f.Write(offset);
                    offset += images[i].Length;
                }
                foreach (var png in images) f.Write(png);
            }
        }
    }

    static int[] Pixels(Bitmap b) {
        var data = b.LockBits(new Rectangle(0, 0, b.Width, b.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        var px = new int[b.Width * b.Height];
        Marshal.Copy(data.Scan0, px, 0, px.Length);
        b.UnlockBits(data);
        return px;
    }

    static bool IsBackground(int argb) {
        int r = (argb >> 16) & 255, g = (argb >> 8) & 255, bl = argb & 255;
        return r >= Light && g >= Light && bl >= Light;
    }

    // Artwork cropped, background transparent, centered on a square canvas
    // with a small margin.
    static Bitmap Square(Bitmap src) {
        int w = src.Width, h = src.Height;
        var px = Pixels(src);
        bool hasAlpha = false;
        foreach (int p in px) if ((p >> 24 & 255) < 255) { hasAlpha = true; break; }
        int x0 = w, y0 = h, x1 = -1, y1 = -1;
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
                if (hasAlpha ? (px[y * w + x] >> 24 & 255) != 0 : !IsBackground(px[y * w + x])) {
                    if (x < x0) x0 = x; if (x > x1) x1 = x;
                    if (y < y0) y0 = y; if (y > y1) y1 = y;
                }
        if (x1 < 0) throw new Exception("the image is blank");
        int cw = x1 - x0 + 1, ch = y1 - y0 + 1;
        int side = (int)(Math.Max(cw, ch) * 1.04);
        var outPx = new int[side * side];
        int ox = (side - cw) / 2, oy = (side - ch) / 2;
        for (int y = 0; y < ch; y++)
            for (int x = 0; x < cw; x++) {
                int p = px[(y0 + y) * w + x0 + x];
                int r = (p >> 16) & 255, g = (p >> 8) & 255, b = p & 255;
                int max = Math.Max(r, Math.Max(g, b)), min = Math.Min(r, Math.Min(g, b));
                int argb;
                if (hasAlpha) {
                    argb = p;
                } else if (max - min < 12) {
                    // Gray: a blend of the black body and the white page.
                    int a = 255 - (r + g + b) / 3;
                    argb = a < 8 ? 0 : (a << 24);
                } else {
                    argb = p | unchecked((int)0xFF000000);
                }
                outPx[(oy + y) * side + ox + x] = argb;
            }
        var square = new Bitmap(side, side, PixelFormat.Format32bppArgb);
        var data = square.LockBits(new Rectangle(0, 0, side, side), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        Marshal.Copy(outPx, 0, data.Scan0, outPx.Length);
        square.UnlockBits(data);
        return square;
    }

    static byte[] Png(Bitmap square, int size) {
        using (var b = new Bitmap(size, size, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(b))
        using (var ms = new MemoryStream()) {
            g.CompositingMode = CompositingMode.SourceCopy;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.SmoothingMode = SmoothingMode.HighQuality;
            using (var wrap = new ImageAttributes()) {
                wrap.SetWrapMode(WrapMode.TileFlipXY);
                g.DrawImage(square, new Rectangle(0, 0, size, size), 0, 0, square.Width, square.Height, GraphicsUnit.Pixel, wrap);
            }
            b.Save(ms, ImageFormat.Png);
            return ms.ToArray();
        }
    }
}
'@

$out = 'crates\app\assets\duman.ico'
New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
[IconMaker]::Make((Resolve-Path $Source).Path, (Join-Path $PWD $out), [int[]](16, 20, 24, 32, 40, 48, 64, 128, 256))
Write-Host "wrote $out ($((Get-Item $out).Length) bytes)"
