$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Security.Principal;
public static class CloakMediaProcess {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  struct STARTUPINFO {public int cb; public IntPtr reserved, desktop, title; public int x,y,w,h,xChars,yChars,fill,flags; public short show,reserved2; public IntPtr r2,stdin,stdout,stderr;}
  [StructLayout(LayoutKind.Sequential)] struct EXTENDED {public STARTUPINFO startup; public IntPtr attributes;}
  [StructLayout(LayoutKind.Sequential)] struct PROCESS {public IntPtr process,thread; public int pid,tid;}
  [StructLayout(LayoutKind.Sequential)] struct CAPS {public IntPtr sid,capabilities; public int count,reserved;}
  [StructLayout(LayoutKind.Sequential)] struct JOBCFG {public long perProcess,perJob; public uint flags; public UIntPtr min,max;public uint active;public UIntPtr affinity;public uint priority,scheduling;}
  [StructLayout(LayoutKind.Sequential)] struct IOCOUNTS { public ulong r1,r2,r3,r4,r5,r6; }
  [StructLayout(LayoutKind.Sequential)] struct JOBLIMIT {public JOBCFG basic;public IOCOUNTS io; public UIntPtr pm,jm,peakProcess,peakJob;}
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] static extern int CreateAppContainerProfile(string name,string display,string description,IntPtr caps,uint n,out IntPtr sid);
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] static extern int DeriveAppContainerSidFromAppContainerName(string name,out IntPtr sid);
  [DllImport("advapi32.dll")] static extern IntPtr FreeSid(IntPtr p);
  [DllImport("kernel32.dll",SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list,int count,int flags,ref IntPtr size);
  [DllImport("kernel32.dll",SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list,int flags,IntPtr attribute,IntPtr data,IntPtr size,IntPtr old,IntPtr oldSize);
  [DllImport("kernel32.dll")] static extern void DeleteProcThreadAttributeList(IntPtr list);
  [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool CreateProcessW(string app,StringBuilder command,IntPtr pa,IntPtr ta,bool inherit,uint flags,IntPtr env,string cwd,ref EXTENDED si,out PROCESS process);
  [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr CreateJobObjectW(IntPtr empty,IntPtr name);
  [DllImport("kernel32.dll",SetLastError=true)] static extern bool SetInformationJobObject(IntPtr job,int kind,ref JOBLIMIT limits,int length);
  [DllImport("kernel32.dll",SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job,IntPtr process);
  [DllImport("kernel32.dll",SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
  [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr h,uint ms);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr h,out int result);
  [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr h,uint reason);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  static void Check(bool ok){if(!ok) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());}
  const string Profile="Regents.Cloak.OfflineMedia.v1";
  static IntPtr Identity(){
    IntPtr sid; int rc=CreateAppContainerProfile(Profile, "Cloak offline media", "Local screenshot and recording search",IntPtr.Zero,0,out sid);
    if(rc==unchecked((int)0x800700B7))rc=DeriveAppContainerSidFromAppContainerName(Profile,out sid);
    Marshal.ThrowExceptionForHR(rc);return sid;
  }
  public static string Sid(){IntPtr s=Identity();try{return new SecurityIdentifier(s).Value;}finally{FreeSid(s);}}
  public static int Run(string app,string worker,string pack,string scratch) {
    IntPtr sid=Identity(),zero=IntPtr.Zero,sz=IntPtr.Zero,attrs=zero,cap=zero,job=zero;
    PROCESS p=new PROCESS(); bool started=false, initialized=false;
    try {
      InitializeProcThreadAttributeList(zero,1,0,ref sz);Check(sz.ToInt64()>0);
      attrs=Marshal.AllocHGlobal(sz);Check(InitializeProcThreadAttributeList(attrs,1,0,ref sz));initialized=true;
      CAPS caps=new CAPS();caps.sid=sid; // zero capabilities, including network
      int cl=Marshal.SizeOf(typeof(CAPS));cap=Marshal.AllocHGlobal(cl);Marshal.StructureToPtr(caps,cap,false);
      Check(UpdateProcThreadAttribute(attrs,0,new IntPtr(0x20009),cap,new IntPtr(cl),zero,zero));
      EXTENDED si=new EXTENDED();si.startup.cb=Marshal.SizeOf(typeof(EXTENDED));si.attributes=attrs;
      job=CreateJobObjectW(zero,zero);Check(job!=zero);
      JOBLIMIT limits=new JOBLIMIT();limits.basic.flags=0x2000; // kill descendants on job close
      Check(SetInformationJobObject(job,9,ref limits,Marshal.SizeOf(typeof(JOBLIMIT))));
      StringBuilder command=new StringBuilder("\""+app+"\" \""+worker+"\" \""+pack+"\" \""+scratch+"\"");
      Check(CreateProcessW(app,command,zero,zero,false,0x08080004,zero,scratch,ref si,out p));started=true;
      Check(AssignProcessToJobObject(job,p.process));Check(ResumeThread(p.thread)!=uint.MaxValue);
      if(WaitForSingleObject(p.process,900000)!=0)throw new Exception("Media search exceeded its time limit.");
      int exit;Check(GetExitCodeProcess(p.process,out exit));return exit;
    } finally {
      if(started){TerminateProcess(p.process,1);CloseHandle(p.thread);CloseHandle(p.process);}
      if(job!=zero)CloseHandle(job);
      if(initialized)DeleteProcThreadAttributeList(attrs);
      if(attrs!=zero)Marshal.FreeHGlobal(attrs);if(cap!=zero)Marshal.FreeHGlobal(cap);FreeSid(sid);
    }
  }
}
'@
$sid = New-Object System.Security.Principal.SecurityIdentifier([CloakMediaProcess]::Sid())
function Grant([string]$dir,[string]$rights) {
  $acl = Get-Acl -LiteralPath $dir
  $rule = New-Object System.Security.AccessControl.FileSystemAccessRule($sid,$rights,'ContainerInherit,ObjectInherit','None','Allow')
  if (-not ($acl.Access | Where-Object { $_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value -eq $sid.Value -and ($_.FileSystemRights -band $rule.FileSystemRights) -eq $rule.FileSystemRights })) {
    $acl.AddAccessRule($rule)
    Set-Acl -LiteralPath $dir -AclObject $acl
  }
}
$pack = $env:CLOAK_MEDIA_PACK
$scratch = $env:CLOAK_MEDIA_SCRATCH
Grant $pack 'ReadAndExecute'
Grant $scratch 'Modify'
$bare = Join-Path $pack 'node_modules\bare-runtime-win32-x64\bin\bare.exe'
exit [CloakMediaProcess]::Run($bare, (Join-Path $pack 'search.cjs'), $pack, $scratch)
