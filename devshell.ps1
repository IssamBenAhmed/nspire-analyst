& "C:\Program Files\Microsoft Visual Studio\2022\Community\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation | Out-Null

if (-not $env:LIBCLANG_PATH -and (Test-Path "C:\Program Files\LLVM\bin\libclang.dll")) {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

$env:BINDGEN_EXTRA_CLANG_ARGS = (
    $env:INCLUDE -split ';' |
    Where-Object { $_ -and (Test-Path $_) } |
    ForEach-Object { "`"-isystem`" `"$($_ -replace '\\','/')`"" }
) -join ' '

$winfspBin = "C:\Program Files (x86)\WinFsp\bin"
if ($env:PATH -notlike "*$winfspBin*") {
    $env:PATH = "$winfspBin;$env:PATH"
}
