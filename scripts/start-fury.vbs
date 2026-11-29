' Silent Windows desktop launcher for Fury Browser Pro (zero console flash)
Option Explicit
Dim shell, fso, repoDir, desktopExe, cmd
Set shell = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")

repoDir = fso.GetParentFolderName(fso.GetParentFolderName(WScript.ScriptFullName))
desktopExe = repoDir & "\target\release\fury-desktop.exe"

If Not fso.FileExists(desktopExe) Then
  MsgBox "未找到发布版桌面端程序：" & desktopExe & vbCrLf & "请先构建 release 二进制。", 16, "Fury Browser Pro"
  WScript.Quit 1
End If

cmd = Chr(34) & desktopExe & Chr(34)
shell.Run cmd, 0, False
