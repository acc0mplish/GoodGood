# 서버 코어와 CLI

GoodGood 창은 Windows 데스크톱과 DirectX 11 장치가 있어야 하지만, Windows Server Core처럼 데스크톱 경험과 GPU가 없는 환경에서는 같은 실행 파일을 `--cli`로 실행해 콘솔에서 사용합니다. 이 모드는 창, 알림 영역, 바로 가기, 단일 인스턴스 잠금, DirectX 장치를 만들지 않고 명령 하나를 실행한 뒤 종료합니다.

```powershell
goodgood.exe --cli system
goodgood.exe --cli processes --sort cpu --limit 20
goodgood.exe --cli --json processes --filter svchost
```

`--cli`는 첫 번째 인수여야 합니다. 전역 옵션과 명령 옵션은 순서와 관계없이 `--json`을 받습니다.

| 전역 옵션 | 설명 |
|---|---|
| `--json` | 결과를 JSON으로 출력합니다. 키는 `pid`, `createTime`, `memory`처럼 인터페이스의 스냅숏과 같은 camelCase를 씁니다. |
| `--locale <태그>` | 출력 언어를 `ko-KR`, `en-US`, `es-ES`, `de-DE`, `ja-JP`, `fr-FR`, `ru-RU` 중 하나로 정합니다. 생략하면 `GOODGOOD_LOCALE`, Windows 표시 언어 순으로 고릅니다. |

## 명령

| 명령 | 내용과 옵션 |
|---|---|
| `system` (`status`) | CPU, 메모리, 커밋, 프로세스·스레드·핸들 수, 가동 시간을 출력합니다. CPU 비율을 계산하도록 약 1초 샘플링합니다. |
| `processes` (`ps`) | 프로세스 목록입니다. `--sort cpu\|mem\|pid\|ppid\|name\|io\|threads\|handles`(기본 `cpu`), `--limit N`, `--filter TEXT`(이름·경로·설명·PID 부분 일치), `--pid PID` |
| `services` | Windows 서비스 목록입니다. `--state running\|stopped\|all`, `--filter TEXT`(서비스 이름·표시 이름·설명·PID) |
| `service <이름> start\|stop\|restart` | 서비스를 제어합니다. 관리자 권한 또는 사용 권한이 부여된 GoodGood 권한 있는 서비스가 필요합니다. |
| `service <이름> start-type auto\|autoDelayed\|manual\|disabled` | 서비스 시작 유형을 바꿉니다. |
| `connections` (`netstat`) | TCP/UDP 끝점, 소유 PID, 방향, 범위, 잘 알려진 서비스를 JSON에는 모두, 표에는 방향과 서비스를 표시합니다. `--state STATE`, `--pid PID`, `--port PORT`(로컬 또는 원격), `--protocol tcp\|tcp6\|udp\|udp6\|ipv4\|ipv6`, `--filter TEXT` |
| `startup` | 로그인 시 시작하는 프로그램 목록입니다. `--state enabled\|disabled\|all`, `--filter TEXT` |
| `startup enable\|disable <ID>` | 시작 항목을 켜거나 끕니다. `ID`는 `startup --json`의 `id` 값입니다. |
| `kill <PID> [--tree] [--force]` | 프로세스를 끝냅니다. `--tree`는 자식 프로세스를 함께 끝내고, `--force`는 관리자 권한으로 직접 실행 중일 때 중요한 프로세스 확인을 건너뜁니다. 관리자 권한 또는 권한 있는 서비스가 필요합니다. |
| `audit` | KISA 2026 Windows 취약점 점검을 실행해 요약과 항목 표를 출력합니다. `--profile server\|pc`(생략하면 Windows 종류에 따라 선택), `--only vulnerable`. [보안 점검](#보안-점검)을 참고합니다. |
| `audit report --out <경로>` | 점검 결과를 파일로 저장합니다. `--format html\|json\|csv`, `--asset-id <값>`, `--include-sensitive`, `--overwrite`, `--profile server\|pc` |
| `version` | 버전을 출력합니다. |

프로세스와 kill은 같은 프로세스 인스턴스인지 확인하기 위해 수집한 생성 시간을 함께 사용하므로, PID가 재사용된 뒤 다른 프로세스를 끝내지 않습니다. 서비스 제어와 프로세스 종료는 창의 호스트와 같이 권한 있는 서비스가 실행 중이면 그 서비스를 거치고, 없으면 현재 계정 권한으로 실행합니다.

## 보안 점검

```powershell
goodgood.exe --cli audit
goodgood.exe --cli --json audit --profile server --only vulnerable
goodgood.exe --cli audit report --out C:\reports\srv01.html --asset-id SRV01
```

- 점검은 설정을 읽기만 하며 조치 명령은 없습니다. 점검을 마치면 취약 항목이 있어도 종료 코드는 `0`이므로, 자동화에서는 `--json` 결과의 `summary`나 `findings[].status`로 판정합니다.
- `audit`의 표와 JSON은 계정 이름, 공유, 경로처럼 민감한 값을 항상 가립니다. `--only vulnerable`은 항목 목록만 줄이며 요약은 전체 점검 항목을 셉니다.
- 파일 형식은 `--format`으로, 생략하면 확장자(`.json`, `.csv`, 그 밖에는 HTML)로 정합니다. HTML은 외부 자원과 스크립트가 없는 한 파일이며 인쇄할 수 있습니다. CSV는 UTF-8 BOM으로 저장하고 수식으로 해석될 수 있는 셀 앞에 `'`를 붙이며, 고지 문구는 담지 않습니다.
- 민감한 값의 원문은 `--include-sensitive`로 저장한 파일에만 들어갑니다. 취약점 목록만으로도 공격에 쓰일 수 있으므로 파일의 접근을 제한합니다.
- 기존 파일은 `--overwrite`를 지정한 경우에만 덮어씁니다. 덮어쓴 파일은 기존 접근 권한을 유지하며, 대상이 링크이면 저장하지 않습니다.
- 표준 권한에서는 일부 항목을 읽지 못하며 읽지 못한 값은 양호로 판정하지 않습니다. 이 점검은 자체 점검이며 정식 취약점 분석·평가를 대신하지 않습니다.

## 출력과 종료 코드

- 사람이 읽는 표는 UTF-8로 출력하며, 콘솔에 연결된 경우 코드 페이지를 프로세스 실행 동안 UTF-8로 바꾼 뒤 원래대로 복원합니다.
- JSON은 한 줄로 출력합니다. 오류는 표준 오류로 나가며 종료 코드 `2`는 잘못된 명령이나 옵션, `1`은 실행 실패, `0`은 성공입니다.
- 프로세스 요약에는 이름·경로·설명, CPU 비율, 전용 작업 집합(`memory`), 작업 집합, 커밋, I/O 속도, 스레드·핸들 수, 세션, GPU·네트워크 값이 들어갑니다. 하드웨어 GPU가 없는 서버에서는 GPU 값이 0이고 GPU 열은 표시되지 않습니다.
- `processes`와 `kill`의 프로세스별 네트워크 값은 관리자 권한에서 ETW를 시작할 수 있을 때만 채워집니다. 표준 권한에서는 0으로 남습니다.

## GUI와의 차이

CLI는 서버 운영과 자동화를 위한 읽기 위주 명령, 보안 점검, 프로세스·서비스 제어만 제공합니다. 창 기반 기능인 성능 곡선, 기록, 트래픽 프록시, 컨테이너, 규칙, 업데이트, 알림 영역은 포함하지 않습니다. GPU 없는 Windows Server의 GUI 실행은 Desktop Experience와 WARP가 필요하며 [하드웨어 데이터](hardware-data.md#시스템-호환-범위)를 참고합니다.
