# KISA 기준 대조와 조치 방법

[점검·조치 구현 계획](kisa-audit-plan.md) 0단계의 결과다. 기준은 KISA 「주요정보통신기반시설 기술적 취약점 분석·평가 방법 상세가이드」(2026) 원본이다. 항목별로 가이드·KESE-KIT 스크립트와 다르게 구현한 부분과 이유는 [가이드·스크립트와 다른 항목](kisa-remediation-differences.md)에 정리했다.

## 기준 대조

- 서버 64개(173–270쪽)와 PC 18개(553–592쪽)의 중요도, 대상, 판단 기준, 조치 방법, 조치 시 영향을 웹판과 대조했다. **판정을 바꾸는 차이는 없다.** 남은 차이는 조사, 번호, 기호와 PC-04의 문장 순서이다. 웹판을 작업용 사본으로 쓸 수 있다.
- **W-47은 원본이 서로 다르다.** 목록표(175쪽)는 "상", 상세(244쪽)는 "하"이다. 나머지 81개는 두 곳의 중요도가 같다. 리포트에는 목록표의 "상"을 쓰고 차이를 함께 적는다.
- W-42의 조치 방법에 적힌 "10,204KB"는 원본에도 있는 오기로 보인다. 판단 기준의 10,240KB를 쓴다.
- 서버 기준의 대상은 Windows Server 2022까지다. 2025에 적용한 결과에는 기준 대상이 아님을 표시한다.
- 원본 2쪽은 판단 기준이 권고이며, 보안 조치와 근거가 있으면 취약 판정도 양호로 볼 수 있다고 밝힌다. 리포트에 담당자가 예외 사유를 적는 칸을 둔다.
- 대조에 쓴 PDF의 SHA-256은 `44fe393981b244147be6af7423d99dc15633c089fad0bcb296cbe2371dde812d`이다. KESE-KIT 저장소의 사본이며 KISA에서 직접 받은 파일과 해시를 비교하지는 않았다.

## 확인 표시

| 표시 | 뜻 |
|---|---|
| 정의 | Windows 11(26300)의 `sceregvl.inf` 또는 관리 템플릿(ADMX)에서 위치와 값을 확인 |
| API | 문서화된 함수이며 `windows` 0.62.2에 있음 |
| 원본 | KISA 원본이 레지스트리 위치를 직접 제시 |
| 미확인 | 가상 머신에서 확인하기 전에는 조치하지 않음 |

실제로 값을 쓰는 시험은 아직 하지 않았다. "재시작" 열은 모두 가상 머신에서 확인할 예상이다.

## 첫 배포판: 자동 조치(R1)

| 항목 | 쓸 값 | 확인 | 재시작 |
|---|---|---|---|
| W-10 | `HKLM\Software\Microsoft\Windows\CurrentVersion\Policies\System` `DontDisplayLastUserName=1` | 정의 | 불필요 |
| W-13 | `HKLM\System\CurrentControlSet\Control\Lsa` `LimitBlankPasswordUse=1` | 정의 | 불필요 |
| W-28 | `HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services` `MinEncryptionLevel=2`. 3 이상이면 유지 | 정의 | 새 연결부터 |
| W-40 | `AuditSetSystemPolicy`로 권고 6개 범주를 추가. 기존 감사는 줄이지 않음 | API | 불필요 |
| W-42 | `EvtSetChannelConfigProperty`, `EvtSaveChannelConfig`로 응용 프로그램·보안·시스템 로그를 10,240KB 이상으로. 더 크면 유지 | API | 최대 크기만 바꾸고 덮어쓰기·보존 설정은 바꾸지 않는다. Windows 2008 이상은 가이드도 덮어쓰기 날짜를 지정할 수 없다고 밝힌다. 재점검은 `retentionNotJudged` 사유를 붙이고 크기만 판정한다 |
| W-48 | `…\Policies\System` `ShutdownWithoutLogon=0` | 정의 | 불필요 |
| W-50 | `…\Control\Lsa` `CrashOnAuditFail=0` | 정의 | 필요. 재시작 뒤에 W-40을 적용 |
| W-55 | `HKLM\System\CurrentControlSet\Control\Print\Providers\LanMan Print Services\Servers` `AddPrinterDrivers=1` | 정의 | 불필요 |
| PC-03 | `HKLM\Software\Microsoft\Windows NT\CurrentVersion\Setup\RecoveryConsole` `SecurityLevel=0`. 최신 Windows에서 실효 없음 | 정의 | 불필요 |
| PC-17 | `HKLM\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer` `NoDriveTypeAutoRun=255` | 정의 | 다시 로그온 |

## 첫 배포판: 승인 후 조치(R2-1)

| 항목 | 쓸 값 | 확인 | 주의 |
|---|---|---|---|
| W-02 | RID 501 계정에 `NetUserSetInfo`로 사용 안 함 설정 | API | 이름이 바뀐 Guest도 RID로 찾는다 |
| W-04, W-08 | `NetUserModalsSet` 수준 3: 임계값 5, 잠금 기간과 초기화 시간 60분 | API | 어느 한쪽만 승인해도 세 값을 함께 기준값으로 조정한다. W-04만 승인하면 잠금 기간과 관찰 창을 60분 이상으로 올리고, W-08만 승인하면 임계값이 1~5가 아닐 때 5로 바꾼다. 둘을 함께 승인하면 W-04 기록이 임계값을, W-08 기록이 잠금 기간과 관찰 창을 맡는다. 둘을 함께 승인해 W-08 쓰기가 실패하면 임계값만 먼저 바뀐 중간 상태가 남을 수 있다. 서비스 계정이 잠길 수 있고, 최신 Windows에서는 기본 Administrator의 원격 로그온도 잠길 수 있음 |
| W-05 | `ClearTextPassword=0` | 공개 API 없음 | 아래 "secedit" 참고 |
| W-07 | `…\Control\Lsa` `EveryoneIncludesAnonymous=0` | 정의 | 익명 접근을 쓰는 백업·응용 프로그램 확인 |
| W-09, PC-01, PC-02 | `NetUserModalsSet` 수준 0: 최소 8자, 최대 90일, 최소 1일, 기억 4개(PC-01 권장 24개) | API | 복잡성은 공개 API 없음. 암호 사용 기간이 90일 이상인 계정이 있으면 최대 사용 기간은 바꾸지 않음 |
| W-12 | 익명 SID/이름 변환 사용 안 함 | 공개 API 없음 | 아래 "secedit" 참고 |
| W-15 | `HKLM\Software\Policies\Microsoft\Cryptography` `ForceKeyProtection=2` | 정의 | 개인 키를 무인으로 쓰는 프로그램이 멈출 수 있음 |
| W-18, PC-05 | `ChangeServiceConfigW`로 허용 목록의 12개 서비스만 중지·사용 안 함. `OpenSCManagerW`와 `OpenServiceW`를 직접 사용한다 | API | 허용 목록에서 뺀 RemoteRegistry(W-44)와 WZCSVC, 조건부 서비스(CryptSvc, Dhcp, Dnscache, hidserv, Spooler, TrkSvr, TrkWks, wuauserv)가 실행 중이면 조치 뒤 재점검 결과가 취약 또는 수동 확인으로 남을 수 있음 |
| W-34 | Telnet 서비스 중지·사용 안 함 | API | 기준 대상은 2012까지. 서비스가 없으면 양호 |
| W-41 | `W32Time\Parameters` `Type=NTP`, `NtpServer=서버,0x8`, `W32Time\TimeProviders\NtpClient` `Enabled=1`(없으면 1로 씀)과 W32Time 서비스 자동 시작·실행 | 정책 위치만 정의 | 시간 서버 입력 필요. 실행 중인 서비스에서 레지스트리 값을 바꾸면 재시작 표시(`pendingRestart`)만 남기고 서비스 자체는 재시작하지 않는다. 멈춘 서비스는 자동 시작으로 바꾸고 시작한다. 도메인 가입 장비는 바꾸지 않음 |
| W-51 | `…\Control\Lsa` `RestrictAnonymous=1`, `RestrictAnonymousSAM=1` | 정의 | 원본의 조치는 두 정책을 모두 요구 |
| W-52, PC-12 | `Winlogon` `AutoAdminLogon=0`. W-52는 `DefaultPassword`도 삭제 | 원본 | 암호 삭제는 되돌릴 수 없음. 키오스크 확인 |
| W-54 | `Tcpip\Parameters`의 4개 값과 `NetBT\Parameters\NoNameReleaseOnDemand=1` | 원본 | 재시작 필요. KISA 경로인 `Tcpip`과 Windows 문서의 `NetBT` 경로에 `NoNameReleaseOnDemand=1`을 모두 쓰며, 어느 값을 Windows가 실제로 읽는지는 가상 머신에서 실측할 항목으로 남음 |
| W-57 | `…\Policies\System` `LegalNoticeCaption`, `LegalNoticeText` | 정의 | 문구 입력 필요. 무인 자동 로그온과 충돌 |
| PC-18 | `HKLM\Software\Policies\Microsoft\Windows NT\Terminal Services` `fAllowToGetHelp=0`, `fAllowUnsolicited=0`. `fAllowUnsolicited` 값이 없으면 체크가 0으로 보므로 새로 만들지 않고 `fAllowToGetHelp`만 쓴다 | 정의 | 원격 지원을 쓰는 헬프데스크 확인. `fAllowUnsolicited`가 없는 경우에는 부분 조치가 됨 |

### secedit

W-05, W-12와 W-09·PC-02의 복잡성은 `windows` 크레이트와 문서에서 공개 쓰기 API를 찾지 못했다. 이 항목에만 Microsoft가 문서화한 `secedit /configure`를 쓴다. `System32`의 절대 경로로 실행하고, 해당 값만 담은 임시 템플릿을 관리자와 SYSTEM만 접근하는 디렉터리에 만들며, 종료 코드와 별개로 값을 다시 읽어 확인한다. samlib과 LSA의 비문서화 함수는 Windows 버전에 따라 깨질 수 있어 쓰지 않는다.

## 다음 판: 접속·역할 영향(R2-2)

| 항목 | 방법 | 확인 |
|---|---|---|
| W-11, W-49 | `LsaAddAccountRights`, `LsaRemoveAccountRights` | API |
| W-16, PC-04 | `NetShareSetInfo`로 공유 권한 변경 | API |
| W-17, PC-04 | `AutoShareServer=0`(PC는 `AutoShareWks=0`), `NetShareDel` | 원본, API |
| W-20 | 어댑터별 `NetbiosOptions=2` | 미확인 |
| W-21–W-24 | IIS 관리 COM. `windows` 크레이트에 정의가 없어 직접 선언해야 함 | 미확인 |
| W-29–W-31 | SNMP 서비스와 레지스트리 | 미확인 |
| W-36 | `…\Terminal Services` `MaxIdleTime=1800000`(30분) | 정의 |
| W-43, W-46, W-58 | `SetNamedSecurityInfoW` | API |
| W-44 | Remote Registry 중지·사용 안 함 | API |
| W-47, PC-16 | 사용자별 `Software\Policies\Microsoft\Windows\Control Panel\Desktop`의 화면 보호기 값 | 정의 |
| W-56 | `LanManServer\Parameters` `AutoDisconnect=15`, `EnableForcedLogOff=1` | 정의 |
| W-59 | `…\Control\Lsa` `LmCompatibilityLevel=3` 이상 | 정의 |
| W-60 | `Netlogon\Parameters` `RequireSignOrSeal`, `SealSecureChannel`, `SignSecureChannel` 모두 1 | 정의 |
| W-64, PC-15 | `INetFwPolicy2`로 세 프로필 사용 | API |
| PC-09 | Internet Explorer 고급 정책 | 미확인 |

## 안내만(R3)

| 이유 | 항목 |
|---|---|
| 담당자의 판단이 필요 | W-01 03 06 14 19 35 37 62, PC-06 08 |
| 설치나 패치가 필요 | W-27 33 38 39 45, PC-10 11 13 14 |
| 디스크 변환 등 위험이 큼 | W-61, PC-07 |
| 도메인 또는 DNS 관리자가 처리 | W-25 32 63 |
| 최신 Windows에는 해당 없음 | W-26 |
| 저장 위치 미확인 | W-53 |

W-53은 `Winlogon`의 `AllocateDASD`로 알려져 있으나 시험한 PC의 `sceregvl.inf`에 없었다. Windows Server에서 위치를 확인하면 R1로 되돌린다.

## 남은 0단계 작업

Windows Server 2016·2019·2022·2025 가상 머신과 시험용 도메인이 있어야 한다.

- 초기 설치본의 취약 항목 수와 `goodgood.exe --cli version` 실행 여부
- 위 표의 쓰기, 재점검, 되돌리기와 재시작 필요 여부
- 특히 확인할 것(위험 순):
  1. W-09: 암호 사용 기간이 90일 이상인 관리자의 NLA 원격 데스크톱, 서비스, 예약 작업
  2. W-04·W-08: 기본 Administrator의 원격 잠금과 콘솔 로그온
  3. W-50 → 42 → 40: 작은 보안 로그와 덮어쓰지 않음 설정에서 재시작 전후의 동작
  4. W-40: 적용 전 값 0, 1, 2, 3 각각의 적용과 되돌리기를 `auditpol /get`으로 대조
  5. `secedit`: 실행 전후의 `secedit /export`를 비교해 지정한 값만 바뀌는지, 실행 중 종료했을 때 값이 나중에 바뀌는지
  6. 단계마다 프로세스를 강제로 끝낸 뒤의 되돌리기, 재시작과 `gpupdate /force` 뒤의 재점검
  7. W-54: `Tcpip`과 `NetBT` 두 경로 중 Windows가 실제로 읽는 값
- W-04와 W-08을 함께 승인하면 W-04 기록이 임계값을 먼저 쓰고 W-08 기록이 잠금 기간과 관찰 창을 나중에 쓴다. W-08 쓰기가 실패하면 임계값만 5로 바뀌고 잠금 기간과 관찰 창은 원래 값(예: 0 또는 해제 시까지)으로 남는 중간 상태가 생긴다. 두 항목을 한 묶음으로 쓰거나 W-08 실패 시 W-04를 되돌리는 보완이 남은 작업이다.
- 적용된 GPO와 보안 템플릿을 읽어 도메인 정책이 정한 항목을 가려내는 방법
