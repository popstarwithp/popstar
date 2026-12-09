<#
.SYNOPSIS
  Compares two look-bench runs (LARP_DRIVE_BENCH=look) picture by picture.

.DESCRIPTION
  For every look-*.bmp in -A with the same file in -B: both are scaled down to 320 wide (box filter) and
  their luma compared (the top -SkipTop share of the height left out: an overlay drawn on the window):
    mad      mean absolute difference, 0-255
    ssim     mean structural similarity over 8x8 blocks (1 = the same)
    far_pct  percent of pixels whose luma differs by more than 48 (large regions changed: missing
             geometry, black or garbage areas)
    luma_a / luma_b  mean luma of each (a black or washed-out picture shows here)
  Traffic, pedestrians and temporal noise differ from run to run, so no pair is pixel-exact: compare
  the scores with those of two runs of the same build (the noise floor).

  Writes <Out>\scores.csv and, per pair, <Out>\side-<name>.png: A | B | difference x4, each at half size.
  Needs Windows PowerShell 5.1 (System.Drawing) and nothing else.

.EXAMPLE
  powershell -File tools\visual\Compare-Shots.ps1 -A runs\base -B runs\next -Out runs\base-vs-next
#>
param(
    [Parameter(Mandatory)][string]$A,
    [Parameter(Mandatory)][string]$B,
    [Parameter(Mandatory)][string]$Out,
    # The share of each picture's height left out at the top (an overlay drawn on the window).
    [double]$SkipTop = 0.05
)
$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;

public static class LookCompare {
    // Luma (0-255) of `bmp` scaled to `w` x `h` by averaging boxes.
    public static double[] Luma(Bitmap bmp, int w, int h, int skip) {
        var data = bmp.LockBits(new Rectangle(0, 0, bmp.Width, bmp.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
        var bytes = new byte[data.Stride * bmp.Height];
        System.Runtime.InteropServices.Marshal.Copy(data.Scan0, bytes, 0, bytes.Length);
        bmp.UnlockBits(data);
        var sum = new double[w * h];
        var count = new int[w * h];
        int used = bmp.Height - skip;
        for (int y = skip; y < bmp.Height; y++) {
            int ty = (int)((long)(y - skip) * h / used);
            int row = y * data.Stride;
            for (int x = 0; x < bmp.Width; x++) {
                int tx = (int)((long)x * w / bmp.Width);
                int i = row + x * 4;
                sum[ty * w + tx] += 0.114 * bytes[i] + 0.587 * bytes[i + 1] + 0.299 * bytes[i + 2];
                count[ty * w + tx]++;
            }
        }
        for (int i = 0; i < sum.Length; i++) sum[i] /= Math.Max(1, count[i]);
        return sum;
    }

    // mad, ssim, far_pct, mean a, mean b
    public static double[] Scores(double[] a, double[] b, int w, int h) {
        double mad = 0, far = 0, ma = 0, mb = 0;
        for (int i = 0; i < a.Length; i++) {
            double d = Math.Abs(a[i] - b[i]);
            mad += d; if (d > 48) far++; ma += a[i]; mb += b[i];
        }
        int n = a.Length;
        const double c1 = 6.5025, c2 = 58.5225;
        double ssim = 0; int blocks = 0;
        for (int by = 0; by + 8 <= h; by += 8) {
            for (int bx = 0; bx + 8 <= w; bx += 8) {
                double sa = 0, sb = 0, saa = 0, sbb = 0, sab = 0;
                for (int y = by; y < by + 8; y++) for (int x = bx; x < bx + 8; x++) {
                    double p = a[y * w + x], q = b[y * w + x];
                    sa += p; sb += q; saa += p * p; sbb += q * q; sab += p * q;
                }
                double m = 64, mua = sa / m, mub = sb / m;
                double va = saa / m - mua * mua, vb = sbb / m - mub * mub, cov = sab / m - mua * mub;
                ssim += ((2 * mua * mub + c1) * (2 * cov + c2)) / ((mua * mua + mub * mub + c1) * (va + vb + c2));
                blocks++;
            }
        }
        return new double[] { mad / n, ssim / Math.Max(1, blocks), 100.0 * far / n, ma / n, mb / n };
    }

    // A | B | |A - B| x 4, each at half size.
    public static void Side(Bitmap a, Bitmap b, string path) {
        int w = a.Width / 2, h = a.Height / 2;
        using (var sa = new Bitmap(a, w, h))
        using (var sb = new Bitmap(b, w, h))
        using (var diff = new Bitmap(w, h, PixelFormat.Format32bppRgb))
        using (var all = new Bitmap(w * 3, h, PixelFormat.Format32bppRgb)) {
            var r = new Rectangle(0, 0, w, h);
            var da = sa.LockBits(r, ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
            var db = sb.LockBits(r, ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
            var dd = diff.LockBits(r, ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb);
            int len = da.Stride * h;
            var pa = new byte[len]; var pb = new byte[len]; var pd = new byte[len];
            System.Runtime.InteropServices.Marshal.Copy(da.Scan0, pa, 0, len);
            System.Runtime.InteropServices.Marshal.Copy(db.Scan0, pb, 0, len);
            for (int i = 0; i < len; i++) pd[i] = (byte)Math.Min(255, 4 * Math.Abs(pa[i] - pb[i]));
            System.Runtime.InteropServices.Marshal.Copy(pd, 0, dd.Scan0, len);
            sa.UnlockBits(da); sb.UnlockBits(db); diff.UnlockBits(dd);
            using (var g = Graphics.FromImage(all)) {
                g.DrawImageUnscaled(sa, 0, 0);
                g.DrawImageUnscaled(sb, w, 0);
                g.DrawImageUnscaled(diff, 2 * w, 0);
            }
            all.Save(path, ImageFormat.Png);
        }
    }
}
'@
New-Item -ItemType Directory -Force $Out | Out-Null
$rows = foreach ($fa in Get-ChildItem $A -Filter 'look-*.bmp' | Sort-Object Name) {
    $fb = Join-Path $B $fa.Name
    if (-not (Test-Path $fb)) { Write-Warning "$($fa.Name): not in $B"; continue }
    $ia = [System.Drawing.Bitmap]::FromFile($fa.FullName)
    $ib = [System.Drawing.Bitmap]::FromFile($fb)
    try {
        if ($ia.Width -ne $ib.Width -or $ia.Height -ne $ib.Height) { Write-Warning "$($fa.Name): sizes differ"; continue }
        $skip = [int]($ia.Height * $SkipTop)
        $w = 320; $h = [int][math]::Round(320.0 * ($ia.Height - $skip) / $ia.Width / 8) * 8
        $s = [LookCompare]::Scores([LookCompare]::Luma($ia, $w, $h, $skip), [LookCompare]::Luma($ib, $w, $h, $skip), $w, $h)
        [LookCompare]::Side($ia, $ib, (Join-Path (Resolve-Path $Out) ("side-" + $fa.BaseName + '.png')))
        [pscustomobject]@{
            name = $fa.BaseName; mad = [math]::Round($s[0], 2); ssim = [math]::Round($s[1], 4)
            far_pct = [math]::Round($s[2], 2); luma_a = [math]::Round($s[3], 1); luma_b = [math]::Round($s[4], 1)
        }
    } finally { $ia.Dispose(); $ib.Dispose() }
}
$rows | Export-Csv -NoTypeInformation (Join-Path $Out 'scores.csv')
$rows | Format-Table -AutoSize | Out-String -Width 200
