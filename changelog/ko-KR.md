# 변경 기록

**한국어** · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

GoodGood 각 버전에서 사용자가 확인할 수 있는 변경 사항입니다. 버전 번호는 날짜와 그날의 릴리즈 순서를 붙인 2027.1.2-1 형식을 따릅니다. 이 파일이 원문이며, 다른 언어의 변경 기록은 이 파일을 항목별로 번역한 것입니다.

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### 새 기능

- 트래픽 캡처 범위와 TLS 복호화 우회 호스트를 설정한다 ([10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** 연결 페이지를 연결·트래픽·API 디버그 3탭으로 재배치한다 ([b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** 트래픽 목록에 흐름 종류 필터와 배지를 추가한다 ([4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** 트래픽 상세에 SSE 스트림 보기와 실시간 이벤트 표시를 추가한다 ([c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- 연결 페이지에 최근 종료된 연결 이력과 그룹 연결 종료를 추가한다 ([8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** 트래픽 브레이크포인트로 요청과 응답을 편집하고 계속하거나 중단한다 ([35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** 트래픽 타이밍을 프록시·스트림 단계와 종료 사유로 세분화한다 ([ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** WebSocket 프레임 목록에 방향 필터와 페이지 로딩·잘림 안내를 추가한다 ([2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** 트래픽 CA 신뢰 상태 확인과 캡처 점검 안내를 추가한다 ([464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- AI 접근에 트래픽 흐름 범위별 읽기와 감사 기록을 추가한다 ([1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- 프록시 연결 안내에 복사용 명령과 클라이언트 프로세스 표시를 추가한다 ([52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** 트래픽 프록시에 일시정지와 기록 보관 상한 설정을 추가한다 ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** 트래픽 재작성 규칙과 로컬 mock 응답을 지원한다 ([fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** 트래픽 요청을 편집해 다시 보내고 새 요청을 작성한다 ([3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### 수정

- 병합한 트래픽 시험 초기화에 새 필드를 채운다 ([6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- 병합한 AI 트래픽 시험 초기화에 새 필드를 채운다 ([2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- 병합한 트래픽 기능의 Clippy 지적과 시험을 정리한다 ([13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- 번역 대체 경로가 링크 자리 표시자를 잃지 않게 한다 ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- 릴리스 날짜를 한국 시간 기준으로 계산한다 ([10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### 새 기능

- **ui:** 선택한 앱에만 프록시를 적용해 실행하는 기능을 추가한다 ([ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74))

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### 수정

- **ui:** Windows 탐색기가 시작한 프로그램을 트리 최상위로 분리한다 ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### 새 기능

- **ui:** 프로세스 트리에서 앱과 서비스를 묶어 하위 합계와 개수를 보여 준다 ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### 수정

- 웹사이트가 날짜와 순번이 붙은 릴리스 변경 기록을 읽게 한다 ([61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581))
- Rust 1.101 Clippy 지적을 정리한다 ([9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0))
- CI 환경의 관리자 실행에서도 감사 템플릿 시험이 정리되게 한다 ([041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4))

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### 수정

- **파일 경로와 링크 추적**: 기록 파일과 압축, 전원·SMART 표식, 규칙 이벤트, 설치 대상, 증적 폴더와 업데이트 설치 관리자를 열고 쓸 때 reparse point와 하드 링크를 검증해, 상승된 GoodGood이나 설치 관리자가 다른 파일을 덮어쓰지 않게 합니다.
- **임시 파일과 출력 경로**: EVTX 내보내기와 PDF 인쇄 출력을 예측 불가한 새 디렉터리에서 선택하고, 설치 관리자 도우미는 관리자 전용 ACL이 있는 디렉터리에서 실행합니다.
- **트래픽 프록시**: 헤더·청크 줄과 WebSocket 프레임·조각 메시지에 크기 상한을 두고 길이 계산 넘침을 막아 악성 사이트가 메모리를 고갈시키거나 프록시를 멈추지 않게 합니다. 민감한 질의 매개변수 이름은 퍼센트 인코딩과 대소문자에 관계없이 가리며, 복사한 curl 명령은 PowerShell에서 안전하게 인용합니다.
- **브라우저·감사·IPC**: PowerShell 감사 화면이 시스템 모듈 경로만 쓰게 하고, 가져온 이벤트 로그는 로컬 공급자 메타데이터만 사용하며, 상승된 상태에서는 증적 리포트를 표준 권한 도우미로 엽니다. AI 브리지와 서비스는 응답한 프로세스가 같은 GoodGood 실행 파일인지 확인하고, 선점된 서비스 파이프 이름은 제한적으로 재시도합니다.
- **기타 입력 검증**: 환경 변수 `WINDIR`과 대체 글꼴 경로, 설치 관리자 `/D`의 UNC 경로, 파일 잠금 조회의 UNC·장치 경로를 검증하고, 드롭한 `HDROP` 핸들과 목록 복사 셀의 수식 트리거를 검사합니다. 웹사이트 릴리스 빌드는 포터블 실행 파일의 서명을 검증합니다.

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### 새 기능

- **탐색기 파일 메뉴**: Windows 10·11 일반 PC에서만 탐색기의 파일·폴더 오른쪽 클릭 메뉴에 “파일을 사용하는 프로세스 찾기”를 추가하고, 선택한 경로를 GoodGood의 파일 사용 프로세스 창으로 엽니다. Windows Server에서는 메뉴를 등록하지 않으며, 설정을 끄거나 제거하면 현재 사용자에게 추가한 항목만 지웁니다. ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **변경된 설정**: 설정 페이지의 “기본값에서 바뀐 항목”에서 기본값과 다른 설정만 현재 값·기본값·분류와 함께 표시하고, 항목을 눌러 해당 설정으로 이동하거나 항목별·전체 기본값으로 되돌립니다. ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **오디오 단축키**: 모든 마이크를 한 번에 음소거하고 각 장치의 원래 상태로 복원하는 동작과 기본 재생·녹음 장치를 다음 장치로 순환하는 동작을 전역 단축키로 켜고 바꿀 수 있습니다. 동작 결과는 포커스를 빼앗지 않는 알림으로 보여 줍니다. ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **환경 변수 편집기**: 사용자·시스템 환경 변수와 PATH를 검증해 편집하고, 저장 전에 자동으로 백업하며 백업에서 복원합니다. 시스템 변수는 저장할 때만 UAC로 확인하고 새 프로세스에 변경을 알립니다. ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **hosts 편집기**: hosts 파일을 주석·인코딩·줄 끝을 보존한 채 편집하고 줄 형식을 검증하며, 저장 전에 자동으로 백업합니다. 쓰기는 UAC로 확인하고 파일이 외부에서 바뀌었으면 덮어쓰기 전에 알립니다. ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **알림 동작**: 설정의 알림 구역에서 알림 소리, 전체 화면 앱을 쓰는 동안 알림 보류, 토스트·풍선 표시 시간을 정합니다. ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **설정 자동 백업**: 프로필 전환·설정 가져오기·업데이트 전에 설정을 자동으로 백업하고, 설정 화면에서 시각·사유·버전이 붙은 백업 목록을 보고 복원합니다. ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **업데이트 표시**: 업데이트를 내려받을 수 있거나 내려받는 중이거나 설치할 준비가 된 동안 트레이 아이콘과 설정 아이콘에 원형 점을 표시하고, 건너뛴 버전에는 표시하지 않습니다. ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### 수정

- **트래픽 프록시 포트**: 트래픽 프록시를 시작할 때 포트가 이미 사용 중이면 다음 빈 포트로 자동으로 바꿔 시작하고 실제 포트를 알립니다.
- **프로세스 트리**: 트리 보기를 기본으로 모두 펼친 상태로 열어 하위 프로세스가 숨지 않게 합니다.
- **트래픽 호스트 건강**: 호스트 건강 목록을 정렬된 표로 표시하고, 선택한 호스트에서 전체 호스트로 돌아가는 단추를 둡니다.

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### 수정

- **버전 표시**: 버전 번호를 날짜와 그날의 릴리스 순번을 붙인 형식(예: `2027.1.2-1`)으로 표시하고, 업데이트 확인과 정식 릴리스 판정이 같은 형식을 따릅니다.

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### 새 기능

- **보안 점검 개요**: 준수율·취약·담당자 확인·조치 가능 지표와 함께 점검 이력 & 리포트 카드를 한 줄에 배치합니다. 카드에 점검 기준, 마지막 점검 시각과 권한, 이전 점검 대비 준수율 변화, 리포트 저장·조치 되돌리기·이력 보기 단추를 두며, 이력 보기에서 최근 점검·조치·저장 리포트를 모두 확인합니다. ([#123](https://github.com/acc0mplish/GoodGood/issues/123), [#124](https://github.com/acc0mplish/GoodGood/issues/124))
- **디스크 용량 단위**: 데이터 및 기록 설정에서 디스크 볼륨·기록 저장 크기·폴더 사용량에 쓸 단위를 자동, MB, MiB, GB, GiB 중에서 고릅니다. ([#130](https://github.com/acc0mplish/GoodGood/issues/130))
- **보안 점검 예외 표시**: 전체 항목 목록에서 예외 사유가 적힌 항목에 “예외” 뱃지를 표시하고, 사유를 지우면 뱃지도 사라집니다. ([#128](https://github.com/acc0mplish/GoodGood/issues/128))

### 수정

- **보안 점검 조치와 출력**: 조치 검토에서 자동 조치 항목과 수동 확인 항목을 나눠 보여 주고, 적용할 항목을 선택하지 않았을 때 안내를 표시합니다. 인쇄 버튼을 제거하고, 예외 사유가 비어 있으면 HTML 리포트의 예외 사유 칸을 출력하지 않습니다. ([#125](https://github.com/acc0mplish/GoodGood/issues/125), [#126](https://github.com/acc0mplish/GoodGood/issues/126), [#127](https://github.com/acc0mplish/GoodGood/issues/127))
- **XLSX 리포트**: 요약·항목별 결과·조치 내역 시트를 모두 글자로 저장하고, 값이 없는 열은 빼며 빈 칸은 `-`로 채워 열이 어긋나지 않게 합니다. 증적 그림은 리포트 폴더와 HTML·PDF·HWPX에만 남깁니다.
- **설정과 대화 상자**: 시작프로그램 및 알림영역의 강제 종료 단축키 제목과 설명 번역을 고치고, 경고 이력 보기와 시스템 상태 스냅숏 대화 상자가 열리게 합니다. ([#129](https://github.com/acc0mplish/GoodGood/issues/129), [#131](https://github.com/acc0mplish/GoodGood/issues/131), [#135](https://github.com/acc0mplish/GoodGood/issues/135))
- **프로세스와 트래픽**: 프로세스 상세 스레드 목록을 기본으로 접고 이름 열을 빼며, 펼칠 때 높이를 제한해 스크롤합니다. 트래픽 프록시가 중지된 상태에서 입력 값이 비어 있으면 저장한 포트나 기본 포트로 시작합니다. ([#133](https://github.com/acc0mplish/GoodGood/issues/133), [#134](https://github.com/acc0mplish/GoodGood/issues/134))
- **개요 페이지 정리**: 탐색과 시작 페이지 선택에서 개요 페이지를 제거하고, 저장된 개요 시작 설정은 프로세스 페이지로 엽니다. ([#132](https://github.com/acc0mplish/GoodGood/issues/132))

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### 새 기능

- **포터블 자동 업데이트**: 포터블 버전이 새 버전을 자동으로 내려받고 종료할 때 설치합니다. 업데이트 뒤 새 버전이 기존 인스턴스로 넘어가지 않게 별도로 시작하며, 설정에서 종료 시 자동 설치를 끌 수 있습니다.
- **프로세스 목록과 트리**: 여러 프로세스를 선택해 한 번에 종료·효율성 모드·우선 순위·일시 중단을 적용합니다. 트리의 자동 접기 깊이와 접힌 부모의 하위 합계를 설정하고, 검색에서 정확 일치와 `/정규식/`, 한정자 도움말을 씁니다. ([#96](https://github.com/acc0mplish/GoodGood/issues/96), [#101](https://github.com/acc0mplish/GoodGood/issues/101), [#102](https://github.com/acc0mplish/GoodGood/issues/102), [#107](https://github.com/acc0mplish/GoodGood/issues/107))
- **프로세스 상세 스레드**: 프로세스 상세에 스레드 목록과 스레드별 CPU 사용률·우선 순위·상태를 표시합니다. 상세를 닫으면 스레드 읽기를 멈춥니다. ([#112](https://github.com/acc0mplish/GoodGood/issues/112))
- **모니터와 트레이**: 작업 표시줄 모니터를 보조 모니터에 붙이고 글자 대비·색·배경 띠를 설정합니다. 모니터 지표별 이름·색·소수 자리·정렬과 사용/전체 형식을 고르며, P/E/LP E 코어와 GPU 엔진별 사용률, 볼륨 사용률을 지표로 추가합니다. 트레이 숫자 아이콘에 온도·VRAM·디스크·배터리 같은 임의 지표를 표시하고, 데스크톱 모니터와 마우스 올림 카드에 상위 프로세스를 보여 줍니다. ([#98](https://github.com/acc0mplish/GoodGood/issues/98), [#104](https://github.com/acc0mplish/GoodGood/issues/104), [#106](https://github.com/acc0mplish/GoodGood/issues/106), [#109](https://github.com/acc0mplish/GoodGood/issues/109), [#110](https://github.com/acc0mplish/GoodGood/issues/110), [#114](https://github.com/acc0mplish/GoodGood/issues/114), [#115](https://github.com/acc0mplish/GoodGood/issues/115))
- **성능·기록·설정**: 개요 대시보드를 시작 페이지로 고르고, 메모리 사용 트리맵과 논리 프로세서 코어 종류·L3 캐시 묶음을 더합니다. 기록 프로세스 목록에 메모리 증가 추세 배지를 표시하고, 서비스의 의존 서비스를 보고 함께 중지하며, 볼륨에서 폴더별 사용량을 찾아봅니다. 업무·게임·절전·서버용 프리셋이 있는 상황별 프로필을 저장하고 전환합니다. ([#92](https://github.com/acc0mplish/GoodGood/issues/92), [#97](https://github.com/acc0mplish/GoodGood/issues/97), [#99](https://github.com/acc0mplish/GoodGood/issues/99), [#100](https://github.com/acc0mplish/GoodGood/issues/100), [#103](https://github.com/acc0mplish/GoodGood/issues/103), [#111](https://github.com/acc0mplish/GoodGood/issues/111), [#113](https://github.com/acc0mplish/GoodGood/issues/113))
- **트래픽 진단**: 트래픽 요청을 이름 조회·연결·TLS·첫 응답·본문 수신 단계로 나눠 병목을 보여 주고, 실패·반복 5xx·느린 응답·인증서 만료 임박을 근거와 확신도가 있는 진단 카드로 정리합니다. 도메인별 오류율과 P50/P95/P99 지연을 요약하고, 본문 없는 기준선을 저장해 변경 전후를 판정합니다. 알려진 서비스와 민감 정보 가리기, 사용자 진단 규칙, 구조화 JSON과 AI 접근 도구를 더합니다. ([#116](https://github.com/acc0mplish/GoodGood/issues/116), [#117](https://github.com/acc0mplish/GoodGood/issues/117), [#118](https://github.com/acc0mplish/GoodGood/issues/118), [#119](https://github.com/acc0mplish/GoodGood/issues/119), [#120](https://github.com/acc0mplish/GoodGood/issues/120), [#121](https://github.com/acc0mplish/GoodGood/issues/121), [#122](https://github.com/acc0mplish/GoodGood/issues/122))
- **숨김 중 경고**: 창이 숨겨지거나 최소화된 동안 경고가 발생하면 트레이 풍선으로 알리고, 클릭하면 성능 페이지를 엽니다. 방해 금지 시간대에는 토스트와 풍선 없이 경고 이력에만 남깁니다. ([#105](https://github.com/acc0mplish/GoodGood/issues/105))

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### 새 기능

- **AI 접근과 조치**: AI 조치 확인 창에 남은 시간과 만료 자동 닫기, 변경 전 현재 값, 종료 제안의 거절 기본 포커스와 되돌릴 수 없음 표시를 더합니다. AI 접근 설정의 연결 실패 시 다시 연결하고 최근 질의 기록을 보여 주며, GoodGood이 숨겨져 있을 때 제안 도착을 알립니다. ([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **프로세스 목록**: 프로세스 상단 고정과 고정한 프로세스만 보기, 관리자·서명 없음·네트워크 사용·규칙 일치 빠른 조건 칩과 강조·숨김, 이름 붙인 검색·정렬·열 구성 프리셋을 더합니다. ([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **프로세스 검사**: 스레드·핸들·모듈·메모리·환경 탭에 연결·소켓 탭을 더해 프로세스의 수신 대기·연결 중 소켓을 보여 줍니다. ([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **사용량 기준과 트레이·경고**: CPU·GPU·메모리·디스크·네트워크 주의·위험 기준을 한 곳에서 정해 표 색·경고·그래프 임계선이 함께 쓰게 하고 색 강조 강도를 고릅니다. 트레이 아이콘이 표시할 지표를 고르며, 경고를 1시간 또는 이번 실행 동안 끄고 알림에서 프로세스 끝내기·규칙 추가·페이지 이동을 실행합니다. 온도 경고 기준은 평균과 최고 코어 중 고릅니다. ([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **기록과 그래프**: 기록 그래프에서 Shift+끌기로 고른 구간의 최소·평균·최대와 발생 시각, 임계값을 넘은 구간을 표시하고 그래프 격자를 켜고 끕니다. ([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **리포트 저장**: 저장 전에 최종 경로·포함 내용·원문 포함 여부를 확인하고 하위 폴더 이름을 고칠 수 있으며, 저장 결과에 형식별 상태·크기·글꼴 누락 경고와 HTML·PDF·HWPX 바로 열기를 제공합니다. ([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **로그 전체 채널**: 읽지 못한 채널을 펼쳐 이름과 사유를 보고 권한 설정이나 관리자 권한으로 이어 갑니다. ([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **웹사이트**: 사이트를 GitHub Pages에서 제공하고, 홈 데모 둘러보기에 AI 접근·프로세스 조치 장과 이 장만 재생, 현재 반영 범위 안내를 더합니다. ([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### 수정

- **HWPX 리포트 사진**: 한컴오피스에서 HWPX 리포트의 사진이 보이지 않던 문제를 고쳐 그림 영역과 투명도, 회전 중심, 빈 텍스트 노드를 바로잡습니다.
- **보안 점검 화면 증적**: PC-05는 가이드 서비스 중 실행 중인 것만 한 화면 목록으로, PC-06은 설치된 프로그램 수와 메신저 후보 요약으로 찍고, PC-09는 확인란 주변만 잘라 표시하며, PC-12 자동 로그온 화면도 첨부합니다.
- **웹 페이지 문구**: 홈 페이지의 대기 시간·곡선 비교·기여 통계 문구에 숫자 대신 코드가 표시되던 문제를 고칩니다.
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### 새 기능

- **리포트 저장**: 저장 메뉴를 ‘리포트 저장…’ 하나로 합치고 고른 폴더에 HTML·CSV·JSON·PDF·HWPX·XLSX 리포트와 항목별 증적, 첨부·촬영 화면, 전후 비교, 관련 로그를 함께 저장합니다. 명령줄의 증적 저장도 같은 형식을 씁니다. ([#71](https://github.com/acc0mplish/GoodGood/issues/71))
- **로그 필터**: 로그 페이지의 채널과 수준 필터에 전체 항목을 더해, 이 PC에서 읽을 수 있는 모든 채널과 모든 수준·보안 감사 결과를 한 번에 조회합니다.
- **AI 접근**: 설정에서 AI 클라이언트가 읽기 전용 MCP(stdio) 서버로 GoodGood을 조회하도록 허용합니다. 프로세스·서비스·시작 항목, 기록과 프로세스 이력, 하드웨어 센서와 볼륨 여유 공간을 조회하며, 설정 화면에 연결 상태와 클라이언트 설정 명령을 표시합니다. ([#72](https://github.com/acc0mplish/GoodGood/issues/72), [#73](https://github.com/acc0mplish/GoodGood/issues/73), [#74](https://github.com/acc0mplish/GoodGood/issues/74))
- **AI 프로세스 조치**: AI 클라이언트가 효율성 모드, 우선 순위(실시간 제외), CPU 선호도 변경이나 단일 프로세스 종료를 제안하면 확인 창에서 수락한 경우에만 `--mcp` 브리지가 실행합니다. 설정의 허용 스위치 두 개는 기본으로 꺼져 있으며, 실행 전 PID·시작 시각·경로를 다시 대조합니다. ([#75](https://github.com/acc0mplish/GoodGood/issues/75))

### 수정

- **작업 표시줄 아이콘**: 업데이트 뒤 작업 표시줄에 고정한 아이콘이 옛 아이콘으로 남던 문제를 고쳤습니다. 시작할 때 고정 바로 가기의 아이콘을 새 실행 파일에 맞춰 갱신합니다.
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### 호환성 깨는 변경

- **권한 있는 서비스**: 프로세스 규칙의 CPU 사용률 상한을 위해 서비스 프로토콜을 14로 올렸습니다. 설치 관리자로 업그레이드하면 서비스도 함께 업데이트되며, 포터블 실행 파일만 바꾼 경우 설정 → 권한에서 권한 있는 서비스를 다시 설치합니다.

### 새 기능

- **전역 명령 팔레트**: 어느 페이지에서나 Ctrl+K로 페이지, 실행 중인 프로세스·서비스·수신 포트, 설정 항목과 주요 명령을 찾아 실행합니다. 방향 키와 Enter, Esc로 조작하며 Ctrl+F 검색과 충돌하지 않습니다. ([#45](https://github.com/acc0mplish/GoodGood/issues/45))
- **프로세스 목록**: 창 선택 조준기로 화면의 창을 지정해 소유 프로세스를 찾습니다. 새 프로세스와 방금 종료된 프로세스는 짧게 강조하고, 수신 대기 포트 열과 실행 파일 상태 배지(디스크에 없음, 임시·무서명)를 표시합니다. ([#46](https://github.com/acc0mplish/GoodGood/issues/46), [#47](https://github.com/acc0mplish/GoodGood/issues/47), [#55](https://github.com/acc0mplish/GoodGood/issues/55), [#70](https://github.com/acc0mplish/GoodGood/issues/70))
- **프로세스 검사**: 모달 대화 상자 대신 목록 아래 도킹 패널로 열어 다른 프로세스로 옮겨 가며 비교합니다. 환경 변수 탭과 오디오 재생 표시·음소거·볼륨 조절, 실행 파일 SHA-256 계산·복사와 외부 조회 링크를 더합니다. ([#48](https://github.com/acc0mplish/GoodGood/issues/48), [#61](https://github.com/acc0mplish/GoodGood/issues/61), [#63](https://github.com/acc0mplish/GoodGood/issues/63), [#64](https://github.com/acc0mplish/GoodGood/issues/64))
- **프로세스 규칙**: 규칙에 CPU 사용률 상한(10–95%)을 추가해 Windows Job Object로 제한합니다. ([#60](https://github.com/acc0mplish/GoodGood/issues/60))
- **기록**: 기록 곡선에서 드래그한 구간을 확대하고 Ctrl+휠이나 +/− 키로 시간축을 확대·축소합니다. 확대한 구간도 시점 조회와 CSV 내보내기에 일관되게 적용합니다. ([#50](https://github.com/acc0mplish/GoodGood/issues/50))
- **성능**: 센서별 세션 최소·최대값과 초기화 단추, GPU를 사용하는 프로세스 목록, 디스크 볼륨별 사용량 막대와 공간 부족 경고를 표시합니다. ([#53](https://github.com/acc0mplish/GoodGood/issues/53), [#54](https://github.com/acc0mplish/GoodGood/issues/54), [#66](https://github.com/acc0mplish/GoodGood/issues/66))
- **디스크와 장치**: 디스크 세부 정보에 SMART 요약 복사와 일일 변화 이력을 추가하고, 장치 페이지에서 드라이버 저장소의 구버전·중복 패키지와 점유 용량을 진단합니다. ([#67](https://github.com/acc0mplish/GoodGood/issues/67), [#68](https://github.com/acc0mplish/GoodGood/issues/68))
- **연결**: 연결 페이지를 앱·프로세스별로 묶어 보고 새로 열린 연결을 잠시 강조합니다. ([#52](https://github.com/acc0mplish/GoodGood/issues/52))
- **로그**: 여러 `.evtx` 파일을 시간순으로 합쳐 보고 표시 시간대를 바꾸며 필터 프리셋을 저장합니다. 설치·텍스트 로그에 일치한 줄 분할 창, 줄 책갈피와 다중 하이라이터를 추가합니다. ([#56](https://github.com/acc0mplish/GoodGood/issues/56), [#57](https://github.com/acc0mplish/GoodGood/issues/57))
- **트래픽**: `.har` 파일을 불러와 오프라인으로 보고, 요청을 다시 보내거나 두 요청의 헤더·본문을 비교합니다. ([#58](https://github.com/acc0mplish/GoodGood/issues/58))
- **컨테이너**: Compose 프로젝트별로 묶어 보고 선택한 컨테이너의 포트·마운트·네트워크·재시작 정책과 최근 사용량을 읽기 전용으로 확인합니다. ([#59](https://github.com/acc0mplish/GoodGood/issues/59))
- **알림과 데스크톱**: 지속 시간 조건을 둔 자원 임계값 경고와 경고 이력, 시간 지정 절전 방지 타이머, 전체 화면 앱 실행 중 데스크톱 모니터 자동 숨김을 추가합니다. 포그라운드 앱을 즉시 종료하는 전역 단축키는 기본으로 꺼져 있습니다. ([#51](https://github.com/acc0mplish/GoodGood/issues/51), [#62](https://github.com/acc0mplish/GoodGood/issues/62), [#49](https://github.com/acc0mplish/GoodGood/issues/49), [#69](https://github.com/acc0mplish/GoodGood/issues/69))
- **시스템 상태 스냅숏**: 기준 스냅숏과 현재 상태를 비교해 시작 항목, 서비스, 수신 포트와 프로세스의 추가·제거·변경을 보여 주고 JSON으로 저장·불러옵니다. ([#65](https://github.com/acc0mplish/GoodGood/issues/65))

### 수정

- **점검 리포트**: 리포트 저장과 인쇄에 첨부한 화면과 Windows 화면 촬영본을 넣고 저장 메뉴를 하나로 합쳤습니다. 취약·수동 확인 항목에 예외 사유를 입력할 수 있으며, 인쇄가 멈추던 문제와 로그 항목 화면에서 돌아가는 길을 고쳤습니다.
- **증적 이미지**: 워터마크를 대각선 위 세 곳으로 줄여 화면을 덜 가리게 하고, 저장 대화 상자가 주 창 위에 뜨고 두 번째 저장도 되게 했습니다.
- **조치 검토**: 조치 검토 대화 상자를 30% 키워 목록과 조치 전후 값을 넓게 보여 줍니다.

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### 새 기능

- **장치 페이지**: 연결된 장치와 드라이버 문제, 메인보드·BIOS·CPU·메모리 모듈 정보를 종류별로 표시하고 USB·PCIe 현재 속도와 지원 속도를 비교해 느린 연결을 판정합니다. 항목을 거르고 정렬하며 장치 관리자 열기와 하드웨어 ID 복사를 지원합니다. ([#35](https://github.com/acc0mplish/GoodGood/issues/35), [#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#38](https://github.com/acc0mplish/GoodGood/issues/38))
- **장치 연결 구조와 기록**: 컨트롤러·허브·포트·장치를 연결 구조로 표시하고 빈 USB 포트와 외장 저장 장치의 연결 끊김 기록을 보여 줍니다. 끊김 기록은 설정에서 켜며 30일 뒤 삭제하고, 성능 페이지와 로그 페이지의 같은 장치로 이동할 수 있습니다. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **장치 목록 저장**: 장치 목록을 CSV·HTML로 저장하고 화면이 없는 서버에서 `--cli devices`로 같은 목록을 출력·저장합니다. 일련번호, 블루투스 주소, 컴퓨터 이름과 사용자가 붙인 이름은 기본으로 넣지 않습니다. ([#39](https://github.com/acc0mplish/GoodGood/issues/39))
- **보안 점검 조치**: 보안 점검 항목 표의 메뉴와 세부 정보에서 그 항목만 선택한 조치 검토 창을 열어 적용하고 되돌릴 수 있습니다. 조치 기능이 배포 빌드에 기본으로 들어갑니다. 수동 확인 항목도 경고를 확인한 뒤 조치할 수 있습니다. ([#34](https://github.com/acc0mplish/GoodGood/issues/34), [#43](https://github.com/acc0mplish/GoodGood/issues/43))
- **설정 내보내기와 가져오기**: 바꾼 설정과 화면 구성을 `.json` 파일로 내보내고 가져오며 명령줄에서도 사용할 수 있습니다. 가져오기를 마치면 현재 화면에 바로 반영합니다. ([#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **시작 프로그램 확장**: 예약된 작업과 RunOnce, Winlogon, AppInit_DLLs, 이미지 실행 옵션 등 고급 자동 실행 위치를 읽기 전용으로 표시합니다. ([#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32))
- **기록 관리**: 기간을 골라 시스템·프로세스 기록을 CSV 두 파일로 내보내고 지난 날짜 기록 파일을 백그라운드에서 압축해 디스크 사용량을 줄입니다. ([#21](https://github.com/acc0mplish/GoodGood/issues/21), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **프로세스 서명과 메모리 덤프**: 프로세스 표와 세부 정보에 실행 파일의 디지털 서명 상태를 표시하고 프로세스 메모리 덤프를 만들어 저장할 수 있습니다. ([#19](https://github.com/acc0mplish/GoodGood/issues/19), [#22](https://github.com/acc0mplish/GoodGood/issues/22))
- **서비스와 네트워크 정보**: 서비스 페이지에서 커널 드라이버를 구분해 표시하고 네트워크 상세에 서브넷 접두사 길이·기본 게이트웨이·DNS 서버를 표시합니다. iSCSI 디스크의 연결 방식도 올바르게 표시합니다. ([#23](https://github.com/acc0mplish/GoodGood/issues/23), [#30](https://github.com/acc0mplish/GoodGood/issues/30), [#31](https://github.com/acc0mplish/GoodGood/issues/31))
- **절전 중 수집**: Modern Standby 중에는 수집을 멈추고 돌아오면 바로 다시 수집합니다. 원격 데스크톱 세션에서는 멈추지 않습니다. ([#17](https://github.com/acc0mplish/GoodGood/issues/17))
- **설정과 안내 문구**: 설정 카드를 넓은 창에서 두 열로 배치하고 긴 안내 문구를 짧게 줄여 자세한 설명은 툴팁으로 옮겼습니다. ([#1](https://github.com/acc0mplish/GoodGood/issues/1), [#2](https://github.com/acc0mplish/GoodGood/issues/2))

- **점검 리포트 형식**: 보안 점검 결과를 HTML, JSON, CSV, PDF, HWPX, XLSX 여섯 형식으로 저장하고 프린터로 인쇄합니다. 항목별 증적 그림과 첨부·촬영한 화면을 리포트에 넣을 수 있고, 문서는 HTML 리포트와 같은 색과 구조를 씁니다. 설정의 “글꼴”에서 Pretendard 또는 Freesentation을 고르면 화면과 리포트에 같은 글꼴이 적용됩니다.
### 수정

- **화면 이동**: 보안 점검의 항목 보기에서 개요로 돌아가는 "개요 보기" 단추를 더하고 로그에서 항목을 연 뒤에도 보기 전환으로 주 화면에 돌아갈 수 있게 했습니다. ([#41](https://github.com/acc0mplish/GoodGood/issues/41), [#42](https://github.com/acc0mplish/GoodGood/issues/42))
- **권한 있는 서비스**: 서비스의 호출자 확인과 정리·복구 처리를 강화했습니다. ([#10](https://github.com/acc0mplish/GoodGood/issues/10))
- **커널 센서**: 일부 메인보드에서 센서를 감지하다 시스템 전체가 멈추던 문제와 AMD SMU 센서 표 크기 문제를 고쳤습니다. ([#5](https://github.com/acc0mplish/GoodGood/issues/5), [#11](https://github.com/acc0mplish/GoodGood/issues/11))
- **디스크 응답 없음**: 응답하지 않는 디스크 하나가 전체 수집을 멈추게 하던 문제를 고쳤습니다. ([#8](https://github.com/acc0mplish/GoodGood/issues/8))
- **창과 종료**: 창을 연 채 종료할 때 응답 없음으로 남거나 화면 관리자가 멈춘 동안 핸들이 늘어나던 문제, 파일 대화 상자가 보이지 않아 주 창이 잠기던 문제를 고쳤습니다. ([#7](https://github.com/acc0mplish/GoodGood/issues/7), [#24](https://github.com/acc0mplish/GoodGood/issues/24), [#25](https://github.com/acc0mplish/GoodGood/issues/25))
- **관리자 실행과 비대화형 세션**: 창을 열 수 없는 세션에서 비정상 종료되던 문제와 관리자 권한으로 새 작업을 실행할 때 폴더와 문서를 열지 못하던 문제를 고쳤습니다. ([#6](https://github.com/acc0mplish/GoodGood/issues/6), [#15](https://github.com/acc0mplish/GoodGood/issues/15))
- **서비스 자동 다시 시작**: 서비스가 예기치 않게 끝나면 자동으로 다시 시작하고 업데이트와 제거 중에는 이전 서비스가 되살아나지 않게 했습니다. ([#16](https://github.com/acc0mplish/GoodGood/issues/16))
- **여러 사용자 네트워크 수집**: 여러 사용자가 관리자 권한으로 실행할 때 프로세스별 네트워크 수집이 서로 끊기던 문제를 고쳤습니다. ([#14](https://github.com/acc0mplish/GoodGood/issues/14))
- **시작 프로그램 표시**: 아주 긴 항목 뒤의 목록이 보이지 않거나 큰 값과 긴 명령 경로가 잘리던 문제를 고쳤습니다. ([#12](https://github.com/acc0mplish/GoodGood/issues/12))
- **진단 로그와 설정 파일 개인정보**: 진단 로그 경로와 설정 내보내기·가져오기에서 계정 이름, 컴퓨터 이름과 장치 일련번호가 남지 않게 했습니다. ([#13](https://github.com/acc0mplish/GoodGood/issues/13), [#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **하드웨어 표시**: 일부 NVMe·SATA 디스크의 온도가 표시되지 않거나 그래픽 카드 팬이 멈춘 것을 0 RPM으로 표시하던 문제를 고쳤습니다. ([#27](https://github.com/acc0mplish/GoodGood/issues/27), [#28](https://github.com/acc0mplish/GoodGood/issues/28), [#29](https://github.com/acc0mplish/GoodGood/issues/29))
- **프로세스 네트워크 상태**: 프로세스별 네트워크 수집이 실패할 때 화면에 이유를 표시하고 추적 세션 자리가 생기면 다시 수집합니다. ([#26](https://github.com/acc0mplish/GoodGood/issues/26))
- **장치 목록 저장**: 화면과 저장·명령줄 목록의 장치 묶음과 건수를 맞추고 저장 파일에 연결 속도를 읽은 시각과 블루투스 모델을 남기며 가상 머신에서는 메모리 속도를 판정하지 않습니다. ([#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#39](https://github.com/acc0mplish/GoodGood/issues/39), [#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **설정 가져오기와 시작 프로그램, 기록 내보내기**: 설정 가져오기 결과를 현재 화면에 바로 반영하고 시작 프로그램 조회가 네트워크 경로에서 제한 시간을 넘지 않게 하며 기록 내보내기의 두 파일을 함께 바꿉니다. ([#18](https://github.com/acc0mplish/GoodGood/issues/18), [#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **의존성 보안**: 보안 권고가 있는 heapless, serde_json, url을 고친 버전으로 올렸습니다. ([#9](https://github.com/acc0mplish/GoodGood/issues/9))
- **점검 화면 증적**: PC-06·PC-07·PC-09·PC-10·PC-13·PC-14·PC-17 항목의 Windows 화면을 자동으로 찍고, 목록에서 고른 행이 가운데에 오도록 맞춥니다.
- **업데이트**: 업데이트 확인과 내려받기가 GitHub에 직접 연결해 이뤄지며, 가속 프록시 설정을 없앴습니다. 업데이트 정보를 찾지 못하면 HTTP 오류 대신 안내 문구를 보여 줍니다.
- **트래픽 프록시 포트**: 포트 칸에 주소(`127.0.0.1:8080`)나 예전 저장 값이 들어 있어도 포트를 정확히 읽어 동작하며, 기본 포트를 4663으로 바꿨습니다. 1–65535의 어느 포트든 쓸 수 있습니다.

### 알려진 제한

- **취약점 조치**: 조치 기능은 보안 설정 변경과 되돌리기만 다루며 Windows 업데이트 설치는 포함하지 않습니다. 실제 서버나 가상 머신에서 값을 쓰고 되돌리는 시험은 아직 하지 않았습니다. ([#34](https://github.com/acc0mplish/GoodGood/issues/34))
- **장치 페이지**: 실제 장치 연결·제거 알림, 절전과 분리 뒤의 연결 끊김 기록, 가상 머신과 다양한 하드웨어에서의 속도 판정은 실제 환경에서 확인해야 합니다. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Windows Server**: 보안 점검, 로그와 장치 페이지는 Windows 11에서만 시험했으며 Windows Server와 도메인 환경에서는 아직 시험하지 않았습니다.
- **WSL의 Docker**: WSL 안에서 실행되는 Docker 엔진은 표시하지 않습니다.

## 2026.12.1 - 2026-12-27

### 새 기능

- **로그 페이지**: Windows 이벤트 로그를 주요 이벤트, 묶어 보기, 모두 보기로 표시합니다. 수준, 기간, ID, 원본과 검색어로 거르고 시간대별 막대에서 구간을 고릅니다. 로그는 읽기만 합니다. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **이벤트 풀이**: 이벤트를 선택하면 본문, 필드, XML과 오류 코드의 뜻을 표시합니다. 보안 로그의 계정과 접속 주소는 “표시”를 누르기 전까지 가립니다. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **실시간과 로그 파일**: 새 이벤트를 실시간으로 표시합니다. 저장된 `.evtx` 파일, Windows 설치 로그와 텍스트 로그를 열고, 이벤트를 CSV나 `.evtx`로 저장합니다. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **관련 로그 보기**: 서비스, 프로세스와 보안 점검 항목에서 관련된 이벤트를 바로 엽니다. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **보안 점검 페이지**: KISA 2026 기준의 Windows 서버 64개 항목 또는 PC 18개 항목을 확인합니다. 설정은 읽기만 합니다. 관리자 권한이 필요하면 GoodGood을 다시 시작해 점검을 이어서 합니다. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **증적 저장**: 점검 결과를 항목별 이미지, Windows 설정 화면, 관련 로그 요약, HTML·CSV 리포트와 SHA-256 목록으로 저장합니다. 이미지에 컴퓨터 이름과 시각을 제목 표시줄이나 워터마크로 표시합니다. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **트래픽 보기**: 연결 페이지에서 GoodGood 프록시를 거친 HTTP, HTTPS, WebSocket 요청과 응답을 확인하고 HAR로 내보냅니다. 연결 목록에 필터와 세부 정보를 추가했습니다. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **명령줄**: `goodgood.exe --cli`로 화면이 없는 서버에서 시스템 요약, 프로세스, 서비스, 연결, 시작 프로그램과 보안 점검을 사용합니다. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **컨테이너 페이지**: Docker 컨테이너의 상태와 사용량을 읽기 전용으로 표시합니다. 이 페이지는 설정에서 켭니다. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **프로세스 검사**: 프로세스의 스레드, 핸들, 모듈과 메모리를 확인합니다. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **앱별 규칙**: 규칙에서 프로세서 선호도, 코어 예약, 전원 계획과 절전 방지를 선택합니다. 앱을 종료하면 전원 계획을 원래대로 되돌립니다. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **규칙 미리 보기와 이벤트**: 규칙을 적용하기 전에 결과를 확인하고 적용한 기록을 봅니다. 설치된 프로그램, 파일이나 폴더에서 앱을 선택할 수 있습니다. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **검색 조건**: 프로세스, 서비스, 연결 등의 목록에서 필드, 크기 단위, 범위로 거르고 조건을 and, or, 괄호로 잇습니다. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **복사**: 추가 작업 메뉴에서 보이는 목록을 표로 복사합니다. 행 메뉴에서 이름, 경로, 명령줄 등을 복사합니다. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **새 아이콘**: 앱 아이콘과 로고를 바꿨습니다. 알림 영역 아이콘의 기본값은 새 로고이며, 이전에 고른 스타일은 유지됩니다. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **설정 페이지**: 넓은 창에서 설정 카드를 두 열로 표시합니다. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### 알려진 제한

- **취약점 조치**: 이 버전은 점검과 증적 저장만 지원하며 설정을 바꾸는 조치 기능은 들어 있지 않습니다.
- **Windows Server**: 보안 점검과 로그 페이지는 Windows 11에서만 시험했습니다. Windows Server와 도메인 환경에서는 아직 시험하지 않았습니다.
- **WSL의 Docker**: WSL 안에서 실행되는 Docker 엔진은 표시하지 않습니다.

### 기타

- **원본과 라이선스**: GoodGood은 [Argus](https://github.com/Ray-lea/Argus)를 바탕으로 만든 수정판입니다. 원본과 같은 AGPL-3.0-or-later 라이선스로 배포합니다.
