param(
    [Parameter(Mandatory)][int]$AppProcessId,
    [Parameter(Mandatory)][string]$ChosenPath,
    [Parameter(Mandatory)][string]$ExpectedTitle,
    [ValidateSet('choose','accept-default','cancel')][string]$Mode = 'choose'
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
    [DllImport("user32.dll")] private static extern IntPtr GetParent(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [StructLayout(LayoutKind.Sequential)] public struct Bounds { public int left,top,right,bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Bounds bounds);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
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
    private static string PathWithin(IntPtr control, IntPtr dialog) {
        var path = new StringBuilder();
        for (IntPtr h=control; h!=dialog && h!=IntPtr.Zero; h=GetParent(h))
            path.Append(Class(h)).Append("#").Append(GetDlgCtrlID(h)).Append("/");
        return path.ToString();
    }
    public static string NativeControls(IntPtr dialog) {
        var controls = new List<string>();
        EnumChildWindows(dialog, (h,unused) => { controls.Add(PathWithin(h,dialog)); return true; }, IntPtr.Zero);
        return String.Join(" ",controls);
    }
    public static bool Cancel(IntPtr dialog) {
        return PostMessage(dialog,273,new IntPtr(2),IntPtr.Zero); // WM_COMMAND, IDCANCEL
    }
    public static bool Confirm(IntPtr dialog) {
        return PostMessage(dialog,273,new IntPtr(1),IntPtr.Zero); // WM_COMMAND, IDOK
    }
    private static IntPtr NameField(IntPtr dialog) {
        var candidates = new List<IntPtr>();
        EnumChildWindows(dialog, (h,unused) => {
            var hierarchy=PathWithin(h,dialog);
            if (Class(h)=="Edit" && hierarchy.IndexOf("Search",StringComparison.OrdinalIgnoreCase)<0 &&
                hierarchy.IndexOf("Breadcrumb",StringComparison.OrdinalIgnoreCase)<0 &&
                hierarchy.IndexOf("Address",StringComparison.OrdinalIgnoreCase)<0) candidates.Add(h);
            return true;
        }, IntPtr.Zero);
        return candidates.Count==1 ? candidates[0] : IntPtr.Zero;
    }
    [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW", CharSet=CharSet.Unicode)] private static extern IntPtr ReadText(IntPtr h, uint msg, IntPtr length, StringBuilder text, uint flags, uint timeout, out IntPtr result);
    public static string CurrentName(IntPtr dialog) {
        IntPtr field=NameField(dialog), result;
        var text=new StringBuilder(2048);
        if (field!=IntPtr.Zero) ReadText(field,13,new IntPtr(text.Capacity),text,2,3000,out result);
        return text.ToString();
    }
    public static bool SelectPath(IntPtr dialog, string path) {
        var field=NameField(dialog);
        if (field==IntPtr.Zero) return false;
        IntPtr result;
        if (SendMessageTimeout(field,12,IntPtr.Zero,path,2,3000,out result)==IntPtr.Zero || result==IntPtr.Zero) return false;
        return Confirm(dialog);
    }
}
'@
$tree = [System.Windows.Automation.TreeScope]
$auto = [System.Windows.Automation.AutomationElement]
$condition = [System.Windows.Automation.Condition]::TrueCondition
$deadline = [DateTime]::UtcNow.AddSeconds(38)
$seen = @{}
$controls = @()
$native = ""
$selection = "No matching controls found"
$dialogHandle = [IntPtr]::Zero
$confirmedHandle = [IntPtr]::Zero
$receipt = Join-Path "$PSScriptRoot/proof" ("picker-" + ($ExpectedTitle -replace '[^a-zA-Z0-9-]','-'))
function Write-Receipt([bool]$closed) {
    [pscustomobject]@{title=$ExpectedTitle; closed=$closed; outcome=$selection; accessibility=$controls; native=$native} |
        ConvertTo-Json | Set-Content -Encoding UTF8 -LiteralPath "$receipt.json"
}
while ([DateTime]::UtcNow -lt $deadline) {
    foreach ($handle in [CloakPicker]::Windows($AppProcessId)) {
        $title = [CloakPicker]::Title($handle)
        $class = [CloakPicker]::Class($handle)
        $seen["$class '$title'"] = $true
        if ($title -ne $ExpectedTitle) { continue }
        $dialogHandle = $handle
        $dialog = $auto::FromHandle($handle)
        $elements = @($dialog.FindAll($tree::Descendants, $condition))
        $controls = @($elements | ForEach-Object { "$($_.Current.ControlType.ProgrammaticName)#$($_.Current.AutomationId) '$($_.Current.Name)'" })
        $native = [CloakPicker]::NativeControls($handle)
        $sent = $false
        if ($Mode -eq 'accept-default') {
            $displayed = [CloakPicker]::CurrentName($handle)
            if ($displayed -notin @($ChosenPath, [IO.Path]::GetFileNameWithoutExtension($ChosenPath))) { $selection = "Expected '$ChosenPath'; filename currently '$displayed'"; continue }
            $selection = "Accepted displayed filename '$displayed'"
            $sent = [CloakPicker]::Confirm($handle)
        } elseif ($Mode -eq 'cancel') {
            $selection = 'Cancelled native destination selection'
            $sent = [CloakPicker]::Cancel($handle)
        } elseif ([IO.File]::Exists($ChosenPath)) {
            # The synthetic archives are in the selected collection. Pick the actual file shown in Explorer.
            $names = @([IO.Path]::GetFileName($ChosenPath), [IO.Path]::GetFileNameWithoutExtension($ChosenPath))
            $matches = @($elements | Where-Object {
                $_.Current.ControlType -in @([System.Windows.Automation.ControlType]::ListItem, [System.Windows.Automation.ControlType]::DataItem) -and $_.Current.Name -in $names
            })
            if ($matches.Count -eq 1) {
                $item = $null
                if ($matches[0].TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$item)) {
                    $item.Select()
                    $selection = "Selected displayed file '$($matches[0].Current.Name)'"
                    $sent = [CloakPicker]::Confirm($handle)
                }
            }
        }
        foreach ($element in $elements) {
            if ($sent -or $Mode -ne 'choose') { break }
            $info = $element.Current
            if ($info.ControlType -notin @([System.Windows.Automation.ControlType]::Edit, [System.Windows.Automation.ControlType]::ComboBox)) { continue }
            $parent = [System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($element)
            $identity = "$($info.Name) $($info.AutomationId) $($parent.Current.Name) $($parent.Current.AutomationId)"
            if ($identity -notmatch 'FileNameControlHost|File name|Folder name|Folder:|\b(1148|1152)\b') { continue }
            $value = $null
            if (!$element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$value)) { continue }
            $ok = $elements | Where-Object {
                $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and
                ($_.Current.AutomationId -eq '1' -or $_.Current.Name -in @('Select Folder','Open','Save'))
            } | Select-Object -First 1
            $invoke = $null
            if (!$ok -or !$ok.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) { continue }
            $value.SetValue($ChosenPath)
            $invoke.Invoke()
            $selection = "Filled '$identity', invoked '$($ok.Current.Name)'"
            $sent = $true
            break
        }
        if (!$sent -and $Mode -eq 'choose') {
            $sent = [CloakPicker]::SelectPath($handle, $ChosenPath)
            if ($sent) { $selection = 'Filled the native filename edit and requested confirmation' }
        }
        if ($sent) {
            $confirmedHandle = $handle
            Start-Sleep -Milliseconds 800
            if (![CloakPicker]::IsWindow($handle) -or [CloakPicker]::Title($handle) -ne $ExpectedTitle) { Write-Receipt $true; return }
            # A folder picker can navigate to the entered directory before accepting it.
            if ($Mode -eq 'choose' -and [IO.Directory]::Exists($ChosenPath)) { [void][CloakPicker]::Confirm($handle) }
            Start-Sleep -Milliseconds 500
            if (![CloakPicker]::IsWindow($handle) -or [CloakPicker]::Title($handle) -ne $ExpectedTitle) { Write-Receipt $true; return }
        }
    }
    # A slow picker can close after the two checks above. A confirmed picker that has gone was accepted.
    if ($confirmedHandle -ne [IntPtr]::Zero -and (![CloakPicker]::IsWindow($confirmedHandle) -or [CloakPicker]::Title($confirmedHandle) -ne $ExpectedTitle)) { Write-Receipt $true; return }
    Start-Sleep -Milliseconds 200
}
Write-Receipt $false
if ($dialogHandle -ne [IntPtr]::Zero) {
    try {
        Add-Type -AssemblyName System.Drawing
        $bounds = New-Object CloakPicker+Bounds
        if ([CloakPicker]::GetWindowRect($dialogHandle, [ref]$bounds)) {
            $bitmap = [Drawing.Bitmap]::new($bounds.right-$bounds.left, $bounds.bottom-$bounds.top)
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            $dc = $graphics.GetHdc()
            $painted = [CloakPicker]::PrintWindow($dialogHandle, $dc, 2)
            $graphics.ReleaseHdc($dc)
            if ($painted) { $bitmap.Save("$receipt.png", [Drawing.Imaging.ImageFormat]::Png) }
            $graphics.Dispose()
            $bitmap.Dispose()
        }
    } catch { Write-Warning "Native picker screenshot was unavailable: $($_.Exception.Message)" }
}
throw "Could not fill '$ExpectedTitle'. $selection. App windows: $($seen.Keys -join ', '). Accessibility controls: $($controls -join '; '). Native controls: $native"
