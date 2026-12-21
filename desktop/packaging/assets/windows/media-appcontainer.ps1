$ErrorActionPreference = 'Stop'
$phase = 'compile'
try {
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
  [StructLayout(LayoutKind.Sequential)] struct SECURITYATTR {public int length;public IntPtr descriptor;public int inherit;}
  [StructLayout(LayoutKind.Sequential)] struct CAPS {public IntPtr sid,capabilities; public int count,reserved;}
  [StructLayout(LayoutKind.Sequential)] struct JOBCFG {public long perProcess,perJob; public uint flags; public UIntPtr min,max;public uint active;public UIntPtr affinity;public uint priority,scheduling;}
  [StructLayout(LayoutKind.Sequential)] struct IOCOUNTS { public ulong r1,r2,r3,r4,r5,r6; }
  [StructLayout(LayoutKind.Sequential)] struct JOBLIMIT {public JOBCFG basic;public IOCOUNTS io; public UIntPtr pm,jm,peakProcess,peakJob;}
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] static extern int CreateAppContainerProfile(string name,string display,string description,IntPtr caps,uint n,out IntPtr sid);
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] static extern int DeriveAppContainerSidFromAppContainerName(string name,out IntPtr sid);
  [DllImport("advapi32.dll")] static extern IntPtr FreeSid(IntPtr p);
  [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr CreateFileW(string path,uint access,uint share,ref SECURITYATTR security,uint mode,uint attributes,IntPtr template);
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
  [DllImport("advapi32.dll",SetLastError=true)] static extern bool OpenProcessToken(IntPtr process,uint access,out IntPtr token);
  [DllImport("advapi32.dll",SetLastError=true)] static extern bool GetTokenInformation(IntPtr token,int type,IntPtr buffer,int length,out int used);
  static void ConfirmSandbox(IntPtr process) {
    IntPtr token;Check(OpenProcessToken(process,8,out token),"open-token");
    try {
      int size;IntPtr flag=Marshal.AllocHGlobal(4);
      try {
        Check(GetTokenInformation(token,29,flag,4,out size),"read-container-token");
        if(Marshal.ReadInt32(flag)!=1)throw new InvalidOperationException("Expected an AppContainer.");
      } finally {Marshal.FreeHGlobal(flag);}
      GetTokenInformation(token,30,IntPtr.Zero,0,out size);Check(size>=4,"capability-count-size");
      IntPtr groups=Marshal.AllocHGlobal(size);
      try {
        int used;Check(GetTokenInformation(token,30,groups,size,out used),"read-capabilities");
        if(Marshal.ReadInt32(groups)!=0)throw new InvalidOperationException("Expected zero capabilities.");
      } finally {Marshal.FreeHGlobal(groups);}
      Console.Error.WriteLine("CloakMedia sandbox=AppContainer capabilities=0");
    } finally {CloseHandle(token);}
  }
  static void Check(bool ok,string step){if(!ok){var error=new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());error.Data["CloakMediaStep"]=step;throw error;}}
  const string Profile="Regents.Cloak.OfflineMedia.v1";
  static IntPtr Identity(){
    IntPtr sid; int rc=CreateAppContainerProfile(Profile, "Cloak offline media", "Local screenshot and recording search",IntPtr.Zero,0,out sid);
    if(rc==unchecked((int)0x800700B7))rc=DeriveAppContainerSidFromAppContainerName(Profile,out sid);
    Marshal.ThrowExceptionForHR(rc);return sid;
  }
  public static string Sid(){IntPtr s=Identity();try{return new SecurityIdentifier(s).Value;}finally{FreeSid(s);}}
  public static int Run(string app,string worker,string pack,string scratch) {
    IntPtr sid=Identity(),zero=IntPtr.Zero,sz=IntPtr.Zero,attrs=zero,cap=zero,job=zero,handles=zero;
    IntPtr invalid=new IntPtr(-1),input=invalid,output=invalid;
    PROCESS p=new PROCESS(); bool started=false, initialized=false;
    try {
      InitializeProcThreadAttributeList(zero,2,0,ref sz);Check(sz.ToInt64()>0,"attribute-size");
      attrs=Marshal.AllocHGlobal(sz);Check(InitializeProcThreadAttributeList(attrs,2,0,ref sz),"initialize-attributes");initialized=true;
      CAPS caps=new CAPS();caps.sid=sid; // zero capabilities, including network
      int cl=Marshal.SizeOf(typeof(CAPS));cap=Marshal.AllocHGlobal(cl);Marshal.StructureToPtr(caps,cap,false);
      Check(UpdateProcThreadAttribute(attrs,0,new IntPtr(0x20009),cap,new IntPtr(cl),zero,zero),"assign-capabilities");
      EXTENDED si=new EXTENDED();si.startup.cb=Marshal.SizeOf(typeof(EXTENDED));si.attributes=attrs;
      // Only these explicit null-device handles may cross the sandbox boundary.
      SECURITYATTR sa=new SECURITYATTR();sa.length=Marshal.SizeOf(typeof(SECURITYATTR));sa.inherit=1;
      input=CreateFileW("NUL",0x80000000,3,ref sa,3,0x80,zero);Check(input!=invalid,"open-stdin");
      output=CreateFileW("NUL",0x40000000,3,ref sa,3,0x80,zero);Check(output!=invalid,"open-output");
      handles=Marshal.AllocHGlobal(IntPtr.Size*2);Marshal.WriteIntPtr(handles,0,input);Marshal.WriteIntPtr(handles,IntPtr.Size,output);
      Check(UpdateProcThreadAttribute(attrs,0,new IntPtr(0x20002),handles,new IntPtr(IntPtr.Size*2),zero,zero),"restrict-handles");
      si.startup.flags=0x100;si.startup.stdin=input;si.startup.stdout=output;si.startup.stderr=output;
      job=CreateJobObjectW(zero,zero);Check(job!=zero,"create-job");
      JOBLIMIT limits=new JOBLIMIT();limits.basic.flags=0x2000; // kill descendants on job close
      Check(SetInformationJobObject(job,9,ref limits,Marshal.SizeOf(typeof(JOBLIMIT))),"set-job-limits");
      StringBuilder command=new StringBuilder("\""+app+"\" \""+worker+"\" \""+pack+"\" \""+scratch+"\"");
      Check(CreateProcessW(app,command,zero,zero,true,0x08080004,zero,scratch,ref si,out p),"create-process");started=true;
      ConfirmSandbox(p.process);Check(AssignProcessToJobObject(job,p.process),"assign-job");Check(ResumeThread(p.thread)!=uint.MaxValue,"resume-worker");
      if(WaitForSingleObject(p.process,900000)!=0)throw new Exception("Media search exceeded its time limit.");
      int exit;Check(GetExitCodeProcess(p.process,out exit),"worker-exit-code");return exit;
    } finally {
      if(started){TerminateProcess(p.process,1);CloseHandle(p.thread);CloseHandle(p.process);}
      if(job!=zero)CloseHandle(job);
      if(initialized)DeleteProcThreadAttributeList(attrs);
      if(input!=invalid)CloseHandle(input);if(output!=invalid)CloseHandle(output);if(handles!=zero)Marshal.FreeHGlobal(handles);
      if(attrs!=zero)Marshal.FreeHGlobal(attrs);if(cap!=zero)Marshal.FreeHGlobal(cap);FreeSid(sid);
    }
  }
}
'@
$phase='profile'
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
$phase='pack-permissions'
Grant $pack 'ReadAndExecute'
$phase='scratch-permissions'
Grant $scratch 'Modify'
$bare = Join-Path $pack 'node_modules\bare-runtime-win32-x64\bin\bare.exe'
$phase='launch'
$exitCode=[CloakMediaProcess]::Run($bare, (Join-Path $pack 'search.cjs'), $pack, $scratch)
if($exitCode -ne 0) {
  [Console]::Error.WriteLine("CloakMedia worker-exit=$exitCode")
  # Bare aborts before opening its entry file on the tested Server 2025 image.
  if($exitCode -eq -1073740791) {
    $edition=Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name InstallationType -ErrorAction SilentlyContinue
    if($edition -like 'Server*') { exit 36 }
  }
  exit 35
}
exit 0
} catch {
  $err=$_.Exception.GetBaseException()
  $step=[string]$err.Data["CloakMediaStep"]
  $native=if($err -is [ComponentModel.Win32Exception]) {$err.NativeErrorCode} else {0}
  $compiler=[regex]::Match([string]$_,'\bCS[0-9]{4}\b').Value
  [Console]::Error.WriteLine("CloakMedia phase=$phase step=$step hresult=$($err.HResult) native=$native compiler=$compiler")
  exit (@{'compile'=30;'profile'=31;'pack-permissions'=32;'scratch-permissions'=33;'launch'=34}[$phase])
}
