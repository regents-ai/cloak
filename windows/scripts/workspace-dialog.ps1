param(
    [Parameter(Mandatory)][int]$AppProcessId,
    [Parameter(Mandatory)][string]$ChosenPath,
    [Parameter(Mandatory)][string]$ExpectedTitle
)

# The standard user's test runs on a secondary Windows logon desktop. The desktop
# accessibility root omits owned common dialogs there. Locate the real window on
# Cloak's UI threads before using the filename field and confirmation button.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
public static class CloakPicker {
    private delegate bool WindowVisitor(IntPtr handle, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumThreadWindows(uint thread, WindowVisitor visit, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumWindows(WindowVisitor visit, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, WindowVisitor visit, IntPtr context);
    [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr handle, uint relationship);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr handle, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr h, StringBuilder s, int size);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr h, StringBuilder s, int size);
    [DllImport("user32.dll")] private static extern int GetDlgCtrlID(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr SendMessageTimeout(IntPtr h, uint message, IntPtr wParam, string value, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr h, uint message, IntPtr wParam, IntPtr lParam);
    public static string Title(IntPtr h) { var s = new StringBuilder(256); GetWindowText(h,s,s.Capacity); return s.ToString(); }
    public static string Class(IntPtr h) { var s = new StringBuilder(128); GetClassName(h,s,s.Capacity); return s.ToString(); }
    public static IntPtr[] Windows(int pid) {
        var windows = new HashSet<IntPtr>();
        WindowVisitor add = (h,unused) => { windows.Add(h); return true; };
        using (var process = Process.GetProcessById(pid)) {
            foreach (ProcessThread t in process.Threads) EnumThreadWindows((uint)t.Id, add, IntPtr.Zero);
        }
        EnumWindows((h,unused) => {
            for (IntPtr owner=h; owner!=IntPtr.Zero; owner=GetWindow(owner,4)) {
                uint id; GetWindowThreadProcessId(owner,out id);
                if (id==pid) { windows.Add(h); break; }
            }
            return true;
        },IntPtr.Zero);
        var all=new IntPtr[windows.Count]; windows.CopyTo(all); return all;
    }
    public static bool SelectPath(IntPtr dialog, string path) {
        IntPtr edit=IntPtr.Zero, button=IntPtr.Zero;
        EnumChildWindows(dialog, (h,unused) => {
            string type=Class(h);
            int id=GetDlgCtrlID(h);
            if (id==1001 && type=="Edit") edit=h;
            if (id==1 && type=="Button") button=h;
            return true;
        }, IntPtr.Zero);
        if (edit==IntPtr.Zero || button==IntPtr.Zero) return false;
        IntPtr result;
        if (SendMessageTimeout(edit,12,IntPtr.Zero,path,2,3000,out result)==IntPtr.Zero || result==IntPtr.Zero) return false;
        return PostMessage(button,245,IntPtr.Zero,IntPtr.Zero); // BM_CLICK
    }
}
'@
$tree = [System.Windows.Automation.TreeScope]
$auto = [System.Windows.Automation.AutomationElement]
$editCondition = [System.Windows.Automation.PropertyCondition]::new($auto::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)
$okCondition = [System.Windows.Automation.PropertyCondition]::new($auto::AutomationIdProperty, '1')
$deadline = [DateTime]::UtcNow.AddSeconds(25)
$seen = @{}
while ([DateTime]::UtcNow -lt $deadline) {
    foreach ($handle in [CloakPicker]::Windows($AppProcessId)) {
        $title = [CloakPicker]::Title($handle)
        $class = [CloakPicker]::Class($handle)
        $seen["$class '$title'"] = $true
        if ($title -ne $ExpectedTitle) { continue }
        if ([CloakPicker]::SelectPath($handle, $ChosenPath)) { return }
        $dialog = $auto::FromHandle($handle)
        $ok = $dialog.FindFirst($tree::Descendants, $okCondition)
        $edit = $dialog.FindAll($tree::Descendants, $editCondition) | Where-Object {
            $_.Current.IsEnabled -and ($_.Current.AutomationId -eq '1001' -or $_.Current.Name -match '^(File name|Folder name|Folder):?$')
        } | Select-Object -First 1
        if (!$edit -or !$ok) { continue }
        $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($ChosenPath)
        $ok.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        return
    }
    Start-Sleep -Milliseconds 200
}
throw "Could not fill '$ExpectedTitle'. Windows owned by the installed app: $($seen.Keys -join ', ')."
