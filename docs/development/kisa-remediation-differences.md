# KISA 가이드·KESE-KIT 스크립트와 다르게 구현한 항목

[기준 대조와 조치 방법](kisa-remediation-methods.md)의 조치는 KISA 「주요정보통신기반시설 기술적 취약점 분석·평가 방법 상세가이드」(2025년 12월판, KESE-KIT 저장소의 사본)와 KESE-KIT의 Windows 조치 PowerShell 스크립트(`skills-ko/kesekit-fix-ko/scripts/cii/windows.md`, 2025년 12월)를 대조해 만들었다. 대부분 항목은 두 원문의 경로·값·타입과 같으며, 아래 항목은 원문과 구현이 다르거나 원문끼리 다르다. 각 항목에서 어느 쪽을 따랐고 왜 그렇게 했는지 적는다. 실제 쓰기·재점검과 세부 동작은 아직 가상 머신에서 확인하지 못한 부분이 있으며, 항목별 확인 항목은 [기준 대조와 조치 방법](kisa-remediation-methods.md)의 "남은 0단계 작업"에 있다.

## 항목별 차이와 이유

### W-54 DoS 방어 레지스트리
- **원문**: KISA 가이드와 KESE-KIT 스크립트는 `HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\NoNameReleaseOnDemand=1`을 쓴다. Windows 문서는 같은 값을 `HKLM\SYSTEM\CurrentControlSet\Services\NetBT\Parameters\NoNameReleaseOnDemand`에서 읽는다고 설명한다.
- **구현**: 두 위치 모두 `REG_DWORD` 1로 쓴다. 점검은 두 위치 중 하나만 1이어도 양호로 본다.
- **이유**: KISA 가이드 경로만 쓰면 가이드 점검 기준과 재점검은 통과하지만 Windows가 `NetBT`만 읽는 환경에서는 실제 NetBIOS 이름 해제 방어가 켜지지 않는다. 가이드 작성 기관의 기준과 Windows 실제 읽는 위치가 달라 어느 한쪽만 쓰면 오탐·미탐이 생기므로 두 위치를 함께 맞춘다. 두 값 모두 `REG_DWORD`이고 재시작 뒤 효력이 생긴다.
- **남은 확인**: 가상 머신에서 두 위치 중 어느 값이 실제 NetBIOS 이름 해제 동작을 바꾸는지 확인한다. 값이 다른 다른 DoS 값(`SynAttackProtect`, `EnableDeadGWDetect`, `KeepAliveTime`)은 `Tcpip\Parameters` 하나만 쓴다.

### W-48 로그온하지 않고 시스템 종료 허용
- **원문**: KISA 가이드의 Windows 2003 이상 조치 사례는 로컬 보안 정책(보안 옵션)을 바꾸는 것이다. KESE-KIT 스크립트는 `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\ShutdownWithoutLogon`을 `REG_SZ`로 쓴다.
- **구현**: `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System\ShutdownWithoutLogon`을 `REG_DWORD` 0으로 쓴다.
- **이유**: Windows 보안 옵션 "로그온하지 않고 시스템 종료 허용"의 `sceregvl.inf`·정책 위치이며 점검과 조치가 같은 위치를 쓴다. `Winlogon`의 `REG_SZ`는 이전 Windows NT 계열 스크립트의 경로·타입으로, 최신 Windows의 보안 옵션과 같은 값으로 매핑되는지 확인되지 않았다. 정책 위치가 아닌 `Winlogon` 값만 바꾸면 점검에서 인정되지 않거나 실제 동작이 바뀌지 않을 수 있다.

### W-57 경고 배너 문구
- **원문**: KISA 가이드의 Windows 2003 이상 조치 사례는 로컬 보안 정책(보안 옵션)이다. KESE-KIT 스크립트는 `Winlogon\LegalNoticeCaption`과 `Winlogon\LegalNoticeText`를 쓴다.
- **구현**: `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System\LegalNoticeCaption`과 `LegalNoticeText`를 쓴다. 점검은 `Policies\System`과 `Winlogon` 두 위치를 모두 읽고 어느 한쪽에 비어 있지 않은 값이 있으면 설정된 것으로 본다.
- **이유**: Windows 보안 옵션의 위치는 `Policies\System`이고 조치와 점검이 같은 위치를 쓴다. 다만 점검이 `Winlogon` 값도 인정하므로, 한 필드는 `Winlogon`에 있고 다른 필드는 `Policies\System`에 있는 섞인 상태에서는 체크가 양호여도 표시 화면이 어떻게 동작하는지 확인되지 않았다. 이런 상태에서는 가상 머신에서 실제 표시를 확인한다. 문구를 바꾸려면 제목과 본문을 모두 입력해야 한다.

### W-28 원격 데스크톱 연결 암호화 수준
- **원문**: KISA 가이드의 Windows 2008 이상 조치 방법은 그룹 정책 "클라이언트 연결 암호화 수준 설정"이다. KESE-KIT 스크립트는 로컬 설정 `HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp\MinEncryptionLevel=3`을 쓴다.
- **구현**: 정책 위치 `HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services\MinEncryptionLevel`에 2 이상을 쓴다. 값이 이미 2 이상이면 유지한다. 점검은 정책 값이 없을 때만 로컬 `RDP-Tcp` 값을 대체로 읽는다(기본값 2).
- **이유**: 가이드의 그룹 정책 설정이 정책 위치에 해당하고, 정책 값이 있으면 Windows가 로컬 `RDP-Tcp` 값보다 정책을 우선한다. KESE의 로컬 값 3은 같은 설정의 다른 위치이자 더 엄격한 값이지만, 가이드가 제시한 정책 위치와 점검 기준에 맞춘다. 원격 데스크톱이 꺼져 있는 PC는 가이드 기준대로 양호 처리한다.

### W-40 감사 정책
- **원문**: KISA 가이드는 로그온/로그오프, 계정 관리, 정책 변경, 개체 액세스, 시스템 이벤트, 감사 정책 변경의 6개 범주를 성공·실패로 설정하도록 한다. KESE-KIT 스크립트는 `auditpol`로 항목별(예: 로그온·로그오프) 예시를 보여 준다.
- **구현**: `AuditSetSystemPolicy`로 6개 범주의 하위 범주 전체에 성공·실패를 더한다. 이미 켜진 감사는 줄이지 않는다.
- **이유**: 최신 Windows의 고급 감사 정책은 범주가 아니라 하위 범주 단위로 동작하고, 범주 수준 API는 그 범주의 모든 하위 범주에 매핑된다. KESE 예시보다 많은 하위 범주(IPsec, 계정 잠금, 특수 로그온, 그룹 등)가 함께 켜질 수 있지만, 가이드의 6개 범주 기준을 충족하고 기존 감사를 끄지 않는 쪽을 택했다. 감사 로그가 빨리 찰 수 있으므로 W-50(`CrashOnAuditFail=0`)을 먼저 적용하고 W-42(로그 크기)와 함께 쓰도록 한다. W-40만 적용하면 감사 로그 손실 위험이 남는다.

### W-41 시간 동기화
- **원문**: KISA 가이드와 KESE-KIT 스크립트는 `w32tm /config /syncfromflags:manual /manualpeerlist:... /update`(+ `/resync`) 같은 외부 명령을 쓴다. 가이드는 시간 서버 입력과 도메인 가입 장비의 정책을 주의하라고 한다.
- **구현**: 외부 프로그램을 쓰지 않는다는 구현 원칙에 따라 `W32Time\Parameters`의 `Type=NTP`, `NtpServer=<서버>,0x8`, `NtpClient\Enabled=1`, `W32Time` 서비스 자동 시작·실행을 레지스트리와 SCM에 직접 쓴다. 정책 위치(`Policies\...`)가 있으면 그룹 정책이 관리하는 것으로 보고 건너뛴다.
- **이유**: `w32tm`은 내부적으로 같은 값을 설정한다. 프로젝트가 PowerShell·외부 명령을 쓰지 않고 `windows` API로 직접 쓰는 원칙을 따랐다. 다만 `w32tm /resync`에 해당하는 즉시 동기화는 하지 않으므로, 서비스에 새 값이 반영되는 시점을 가상 머신에서 확인하고 필요하면 재부팅 또는 서비스 재시작을 안내한다. KESE는 서버 하나만 지정하는 예시이고 구현은 `NtpServer` 값에 플래그 `0x8`을 붙인다.

### W-42 이벤트 로그 크기·덮어쓰기
- **원문**: 판단 기준은 "최대 로그 크기 10,240KB 이상, 90일 이후 이벤트 덮어씀"이다. KESE-KIT 스크립트는 `Limit-EventLog -OverflowAction OverwriteOlder -RetentionDays 90`을 함께 실행한다. 가이드 원문은 Windows 2008 이상에서 덮어쓰기 날짜 지정이 불가능하다고 밝힌다.
- **구현**: `EvtSetChannelConfigProperty`와 `EvtSaveChannelConfig`로 응용 프로그램·보안·시스템 로그의 최대 크기만 10,240KB 이상(더 크면 유지)으로 늘린다. 덮어쓰기 동작·보존 기간은 바꾸지 않는다. 점검은 크기만 판정하고 `retentionNotJudged` 사유를 붙인다.
- **이유**: 최신 Windows 이벤트 로그 채널은 2008 이후 90일 덮어쓰기 날짜 설정을 노출하지 않으므로(KISA 가이드도 같은 제한을 적음) 크기만 조치해 점검 결과와 맞춘다. 덮어쓰지 않음으로 설정된 서버에서 감사 정책(W-40)을 함께 적용하면 로그가 가득 찰 수 있으므로, 운영자는 기존 덮어쓰기 정책을 확인해야 한다.

### W-18, PC-05 불필요한 서비스
- **원문**: KISA 가이드는 조건 없이 불필요한 서비스 목록과 조건부 목록을 제시한다. KESE-KIT 스크립트는 `CryptSvc`, `DHCPClient`, `TrkWks/TrkSvr`, `HidServ`, `IMAPICD`, `Spooler`, `RemoteRegistry`, `WZCSVC` 등을 중지 예시로 보여 준다.
- **구현**: 자동 조치 허용 목록은 12개(`Alerter`, `Browser`, `ClipSrv`, `ERSvc`, `ImapiService`, `Irmon`, `Messenger`, `mnmsrvc`, `simptcp`, `upnphost`, `WerSvc`, `WmdmPmSN`)다. `RemoteRegistry`(W-44 항목에서 따로 다룸), `WZCSVC`(무선 설정, 중지하면 무선 연결이 끊길 수 있음), 조건부 서비스(`CryptSvc`, `Dhcp`, `Dnscache`, `hidserv`, `Spooler`, `TrkSvr`, `TrkWks`, `wuauserv`)는 자동으로 끄지 않는다.
- **이유**: 서버 운영에 필요한 서비스(DHCP·DNS·암호화·인쇄·작업 그룹·Windows Update 등)를 자동으로 중지하면 접속·관리에 영향이 생길 수 있어 허용 목록을 보수적으로 두었다. 그 결과 `RemoteRegistry`·`WZCSVC`·조건부 서비스가 실행 중이면 조치 뒤 재점검 결과가 W-18 취약 또는 수동 확인(`servicesNeedReview`)으로 남을 수 있다. W-44와 가이드의 조건부 서비스 처리를 함께 확인해야 양호가 된다.

### W-52, PC-12 자동 로그온
- **원문**: KISA 가이드 PC-12의 조치 사례는 `AutoAdminLogon` 값이 없으면 문자열 `"0"`을 만들라고 한다. W-52는 저장된 `DefaultPassword` 삭제를 포함한다.
- **구현**: `AutoAdminLogon`이 없거나 `"0"`이면 자동 로그온이 꺼진 것으로 보고 쓰지 않는다. 값이 있으면 `"0"`으로 바꾸고, W-52만 `DefaultPassword`를 삭제한다.
- **이유**: 값이 없는 상태를 이미 꺼진 상태로 보는 점검 기준과 조치를 일치시켜 불필요한 레지스트리 값을 만들지 않는다. `DefaultPassword` 삭제는 되돌릴 수 없으므로 W-52에서만 수행하고 화면에서 추가 확인을 받는다.

### PC-17 자동 실행 끄기
- **원문**: KISA 가이드는 그룹 정책 "자동 실행 끄기" 또는 제어판의 사용자별 자동 실행 해제를 안내한다. KESE-KIT 스크립트에는 해당 조치 예시가 없다.
- **구현**: `HKLM\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer\NoDriveTypeAutoRun=255`(모든 드라이브 자동 실행 끄기 정책)를 쓴다.
- **이유**: 가이드의 그룹 정책 "자동 실행 끄기"에 해당하는 정책 레지스트리 값이다. 사용자별 제어판 설정은 계정마다 달라 한 번에 서버 전체에 적용하기 어렵다. 조치 뒤에도 점검은 절차 확인이 필요하다는 수동 확인 사유(`procedureUnverified`)를 남기는데, 값 설정만으로 자동 실행이 꺼졌는지 정책 적용 절차까지 확인할 수 없기 때문이다.

### W-12 익명 SID/이름 변환 사용 안 함
- **원문**: KISA 가이드는 보안 옵션 "익명 SID/이름 변환 사용 안 함"을 로컬 보안 정책에서 설정한다. KESE-KIT 스크립트는 그룹 정책 안내 위주이며 별도 레지스트리 조치 스크립트가 없다.
- **구현**: 공개 쓰기 API가 없어 `secedit /configure`의 `[System Access]` `LSAAnonymousNameLookup = 0`으로 쓴다. 점검은 LSA 정책 DACL을 읽는다.
- **이유**: 이 보안 옵션은 문서화된 단일 레지스트리 값이 아니라 LSA 정책으로 저장된다. `samlib`·LSA의 비공개 함수 대신 Microsoft 문서화 도구 `secedit`을 쓰는 프로젝트 결정에 따랐다. KESE 스크립트에는 같은 값을 직접 쓰는 예가 없어 가이드의 보안 옵션과 Windows 저장 방식을 함께 대조해 구현했다.

### secedit 템플릿 방식
- **원문**: KESE-KIT 스크립트는 `secedit /export`로 현재 정책을 통째로 내보낸 뒤 한 줄만 고쳐 `local.sdb`에 적용한다.
- **구현**: 바꿀 `[System Access]` 값만 담은 임시 템플릿을 만들어 관리자·SYSTEM 전용 임시 폴더에서 `secedit /configure /areas SECURITYPOLICY`로 적용하고, 종료 코드와 별개로 값을 다시 읽는다. W-05(`ClearTextPassword`), W-09·PC-02(암호 복잡성), W-12(`LSAAnonymousNameLookup`)에만 쓴다.
- **이유**: 전체 템플릿을 내보내 다시 쓰면 export와 configure 사이에 바뀐 다른 정책 값을 오래된 값으로 덮어쓸 수 있어, 바꾸는 값만 담아 부작용 범위를 줄였다. 다만 템플릿에 없는 `[System Access]` 값이 유지되는지, 임시 데이터베이스가 `local.sdb` 정책과 어긋나 재부팅·`gpupdate`에서 되돌려지지 않는지는 이 개발 PC에서 쓰기 없이 확인할 수 없어 가상 머신 확인 항목으로 남겨 두었다. KESE-KIT 방식과 실제 결과를 비교한다.

### W-04·W-08 계정 잠금 정책
- **원문**: 가이드는 W-04(잠금 임계값)와 W-08(잠금 기간·초기화 시간)을 별도 항목으로 제시한다.
- **구현**: 한쪽만 승인해도 `NetUserModalsSet` 수준 3으로 잠금 임계값·기간·관찰 창 세 값을 함께 기준값(임계값 5회, 기간·관찰 창 60분 이상)으로 맞춘다. 둘을 함께 고르면 W-04 기록은 임계값을, W-08 기록은 시간 값을 맡는다. 잠금이 꺼져 있을 때 "관리자가 해제할 때까지"(`LOCKED_FOREVER`)였던 기간은 임계값을 켜는 경우 짧게라도 잠기지 않도록 60분 이상으로 바꾼다.
- **이유**: Windows는 세 값을 함께 읽고, 잠금이 꺼져 있으면 기간·관찰 창이 의미가 없다. 승인한 항목만 바꾸면 다른 항목이 계속 취약으로 남거나 의도와 다른 잠금 동작이 생길 수 있어 세 값을 함께 맞춘다. 운영자가 의도한 별도 잠금 정책(예: 30분)이 있으면 적용 전 계획에서 바뀔 값을 확인해야 한다. 둘을 함께 승인한 뒤 W-08 쓰기만 실패하면 임계값만 바뀐 중간 상태가 남을 수 있다(남은 위험).

### KISA 보안 공지
- KESE-KIT의 KISA 보안 공지 데이터(`advisories.json`, `overview.md`, `vendor-index.md`, `threat-response.md`)를 확인한 결과, 이 문서의 Windows 항목 판단 기준을 바꾸는 공지는 2025년 12월 기준으로 확인되지 않았다. 공지는 주로 제품·CVE 업데이트 권고이므로 패치 항목(W-27, W-38 등)의 기준은 별도로 확인해야 한다.
