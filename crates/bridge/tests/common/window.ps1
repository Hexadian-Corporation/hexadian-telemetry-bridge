# Waits for the window of a program, writes its text and presses one of its buttons.
param([Parameter(Mandatory)][int]$Process, [Parameter(Mandatory)][int]$Button)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -Namespace Win -Name User -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern uint GetDlgItemText(IntPtr window, int item, System.Text.StringBuilder text, int size);
[DllImport("user32.dll")]
public static extern bool PostMessage(IntPtr window, uint message, IntPtr button, IntPtr zero);
'@
$text = 0xFFFF
$command = 0x0111

$program = Get-Process -Id $Process
$end = (Get-Date).AddSeconds(30)
while ($program.MainWindowHandle -eq 0) {
    if ((Get-Date) -gt $end) { throw 'no window' }
    Start-Sleep -Milliseconds 200
    $program.Refresh()
}
$said = [Text.StringBuilder]::new(4096)
[Win.User]::GetDlgItemText($program.MainWindowHandle, $text, $said, $said.Capacity) | Out-Null
$said.ToString()
[Win.User]::PostMessage($program.MainWindowHandle, $command, [IntPtr]$Button, [IntPtr]::Zero) | Out-Null
