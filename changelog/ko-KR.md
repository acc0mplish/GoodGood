# 변경 기록

**한국어** · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

GoodGood 각 버전에서 사용자가 확인할 수 있는 변경 사항입니다. 버전 번호는 연도와 월, 그 달의 릴리즈 순서를 붙인 2026.11.0 형식을 따릅니다. 이 파일이 원문이며, 다른 언어의 변경 기록은 이 파일을 항목별로 번역한 것입니다.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### 호환성 깨는 변경

- **권한 있는 서비스**: 서비스 프로토콜이 바뀝니다. 설정에서 서비스를 업데이트하기 전까지 규칙은 GoodGood 자체 권한으로 실행됩니다. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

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

### 수정

- **디스크 세부 정보**: 디스크를 읽는 중에 시스템이 비정상 종료되면 다음 시작부터 자동 읽기를 멈춥니다. “다시 읽기”를 누르면 다시 읽습니다. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **팁**: 접은 팁 상자가 다시 시작한 뒤에도 나타나지 않습니다. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### 알려진 제한

- **취약점 조치**: 이 버전은 점검과 증적 저장만 지원하며 설정을 바꾸는 조치 기능은 들어 있지 않습니다.
- **Windows Server**: 보안 점검과 로그 페이지는 Windows 11에서만 시험했습니다. Windows Server와 도메인 환경에서는 아직 시험하지 않았습니다.
- **WSL의 Docker**: WSL 안에서 실행되는 Docker 엔진은 표시하지 않습니다.

## 2026.11.0 - 2026-11-20

### 호환성 깨는 변경

- 식별자가 `dev.goodgood.taskmanager`로 바뀌어 이전 버전의 설정, 기록과 캐시를 읽지 않습니다. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- 라이선스가 AGPL-3.0-or-later에서 Apache-2.0으로 바뀌고 winget 패키지 식별자가 acc0mplish.GoodGood으로 바뀝니다. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### 새 기능

- GoodGood으로 이름을 바꾸고 한국어를 원문 언어로 삼는다 ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Apache License 2.0으로 재라이선스하고 저장소 주소를 acc0mplish로 옮긴다 ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- 스크롤바를 Win11 오버레이식으로 자동 숨긴다 ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- 릴리스 버전을 YYYY.MM.N 체계로 바꾼다 ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### 수정

- 빈 후원자 목록에서도 웹사이트가 빌드되게 한다 ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
