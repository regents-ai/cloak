param(
    [Parameter(Mandatory)][int]$AppProcessId,
    [Parameter(Mandatory)][string]$ChosenPath,
    [Parameter(Mandatory)][string]$ExpectedTitle
)

# Only interact with a Common Item Dialog owned by the installed Cloak process.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class DialogProcess {
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr handle, uint relationship);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr handle, out uint pid);
    public static bool OwnedBy(int handle, int pid) {
        IntPtr current = new IntPtr(handle);
        while (current != IntPtr.Zero) {
            uint owner;
            GetWindowThreadProcessId(current, out owner);
            if (owner == pid) return true;
            current = GetWindow(current, 4);
        }
        return false;
    }
}
'@
$tree = [System.Windows.Automation.TreeScope]
$auto = [System.Windows.Automation.AutomationElement]
$dialogCondition = [System.Windows.Automation.PropertyCondition]::new($auto::ClassNameProperty, '#32770')
$editCondition = [System.Windows.Automation.PropertyCondition]::new($auto::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)
$okCondition = [System.Windows.Automation.PropertyCondition]::new($auto::AutomationIdProperty,'1')
$deadline = [DateTime]::UtcNow.AddSeconds(25)
$seen = @{}
while ([DateTime]::UtcNow -lt $deadline) {
    foreach ($dialog in $auto::RootElement.FindAll($tree::Children, $dialogCondition)) {
        if (![DialogProcess]::OwnedBy($dialog.Current.NativeWindowHandle, $AppProcessId)) { continue }
        $title = $dialog.Current.Name
        $seen[$title] = $true
        if ($title -ne $ExpectedTitle) { continue }
        $ok = $dialog.FindFirst($tree::Descendants, $okCondition)
        $edits = @($dialog.FindAll($tree::Descendants, $editCondition) | Where-Object { $_.Current.IsEnabled })
        # Standard IFileDialog uses ID 1001 for the name field inside combo control 1148.
        $edit = $edits | Where-Object { $_.Current.AutomationId -eq '1001' -or $_.Current.Name -match '^(File name|Folder name|Folder):?$' } | Select-Object -First 1
        if (!$edit -or !$ok) { continue }
        $value = $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
        $value.SetValue($ChosenPath)
        $ok.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        return
    }
    Start-Sleep -Milliseconds 200
}
throw "Could not fill the app native picker named '$ExpectedTitle'. Dialogs observed: $($seen.Keys -join ', ')."
