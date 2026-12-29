# Cross builds of gpui_renderer_d3d11 0.3.0 need bytecode from the same crate.
# Native MSVC builds with the Windows SDK already invoke fxc via build.rs.
param(
    [Parameter(Mandatory)][string]$Shader,
    [string]$Output = '.runtime/shaders'
)

$ErrorActionPreference = 'Stop'
if (-not ('RayKoi.Shaders' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;

namespace RayKoi {
    public static class Shaders {
        [ComImport, Guid("8BA5FB08-5195-40e2-AC58-0D989C3A0102"),
         InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface Blob {
            [PreserveSig] IntPtr GetBufferPointer();
            [PreserveSig] UIntPtr GetBufferSize();
        }

        [DllImport("d3dcompiler_47.dll", ExactSpelling = true, CharSet = CharSet.Ansi)]
        [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
        private static extern int D3DCompile(
            byte[] source, UIntPtr length, string name, IntPtr defines, IntPtr include,
            string entry, string profile, uint flags1, uint flags2, out Blob code, out Blob error);

        public static void Compile(byte[] source, string entry, string profile, string file) {
            Blob code, error;
            int result = D3DCompile(source, (UIntPtr)source.Length, "shaders.hlsl",
                IntPtr.Zero, IntPtr.Zero, entry, profile, 1u << 15, 0, out code, out error);
            try {
                if (result < 0) {
                    if (error != null) throw new Exception(Marshal.PtrToStringAnsi(error.GetBufferPointer()));
                    Marshal.ThrowExceptionForHR(result);
                }
                var bytes = new byte[checked((int)code.GetBufferSize())];
                Marshal.Copy(code.GetBufferPointer(), bytes, 0, bytes.Length);
                File.WriteAllBytes(file, bytes);
            } finally {
                if (code != null) Marshal.ReleaseComObject(code);
                if (error != null) Marshal.ReleaseComObject(error);
            }
        }
    }
}
'@
}
$source = [IO.File]::ReadAllBytes((Get-Item -LiteralPath $Shader).FullName)
$dir = (New-Item -Path $Output -ItemType Directory -Force).FullName
foreach ($name in 'quad','opaque_quad','shadow','path_tile','underline','monochrome_sprite','subpixel_sprite','polychrome_sprite') {
    [RayKoi.Shaders]::Compile($source, ($name + '_vertex'), 'vs_4_1', (Join-Path $dir ($name + '_vs.cso')))
    [RayKoi.Shaders]::Compile($source, ($name + '_fragment'), 'ps_4_1', (Join-Path $dir ($name + '_ps.cso')))
}
Write-Output "Compiled 16 GPUI shaders in $dir"
