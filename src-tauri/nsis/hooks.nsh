; Read by the installer of Tauri for Windows before its own parts.
;
; Before it replaces or removes the app, the installer has the Restart Manager of Windows close
; it. It names the file of the app to it, and then every program that has this file open is
; closed, also a virus scanner that looks at it or the service that runs a build. And if one of
; them cannot be closed, nothing is installed (https://github.com/tauri-apps/tauri/issues/16809).
; Here the processes that were started from the file are named instead: only the app is closed.

!if ${NSIS_PTR_SIZE} = 8
  !define PROCESSENTRY32W_SIZE 568
!else
  !define PROCESSENTRY32W_SIZE 556
!endif

!macroundef RestartManager_RegisterFile
; Leaves 0 in $0, as the installer goes on only then.
!macro RestartManager_RegisterFile handle path
  System::Store S
  StrCpy $9 "${path}"
  ; The names of processes are long ones. Without the file there is no process of it.
  System::Call 'kernel32::GetLongPathNameW(w r9, w .r9, i ${NSIS_MAX_STRLEN}) i .r0'
  ${If} $0 <> 0
    System::Call 'kernel32::CreateToolhelp32Snapshot(i 2, i 0) p .r1' ; TH32CS_SNAPPROCESS
    ${If} $1 P<> -1
      System::Alloc ${PROCESSENTRY32W_SIZE}
      Pop $2
      System::Call '*$2(i ${PROCESSENTRY32W_SIZE})'
      System::Call 'kernel32::Process32FirstW(p r1, p r2) i .r0'
      ${While} $0 <> 0
        System::Call '*$2(i, i, i .r3)' ; th32ProcessID
        ; PROCESS_QUERY_LIMITED_INFORMATION. It is refused for processes of other users.
        System::Call 'kernel32::OpenProcess(i 0x1000, i 0, i r3) p .r4'
        ${If} $4 P<> 0
          StrCpy $5 ""
          System::Call 'kernel32::QueryFullProcessImageNameW(p r4, i 0, w .r5, *i ${NSIS_MAX_STRLEN})'
          ${If} $5 == $9
            ; A number is given to another process once its own has ended. With the time of its
            ; start it means this one.
            System::Call 'kernel32::GetProcessTimes(p r4, *l .r6, *l, *l, *l)'
            System::Call '*(i r3, l r6) p .r7' ; RM_UNIQUE_PROCESS
            System::Call 'RSTRTMGR::RmRegisterResources(i ${handle}, i 0, p 0, i 1, p r7, i 0, p 0)'
            System::Free $7
          ${EndIf}
          System::Call 'kernel32::CloseHandle(p r4)'
        ${EndIf}
        System::Call 'kernel32::Process32NextW(p r1, p r2) i .r0'
      ${EndWhile}
      System::Free $2
      System::Call 'kernel32::CloseHandle(p r1)'
    ${EndIf}
  ${EndIf}
  System::Store L
  StrCpy $0 0
!macroend
