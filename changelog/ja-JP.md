# 更新履歴

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · **日本語** · [Français](fr-FR.md) · [Русский](ru-RU.md)

GoodGood の各バージョンにおける、利用者向けの変更内容です。バージョン番号は、年と月、その月のリリース順を付けた 2026.11.0 形式に従います。このファイルは[韓国語の更新履歴](ko-KR.md)を翻訳したもので、各項目が原文に対応しています。

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### 互換性のない変更

- **特権サービス**：サービスのプロトコルが変わりました。設定でサービスを更新するまで、ルールは GoodGood 自身の権限で実行されます。（[d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb)）

### 新機能

- **ログ ページ**：Windows イベント ログを「主要なイベント」「まとめて表示」「すべて表示」で表示します。レベル、期間、ID、ソース、検索語で絞り込み、時間帯の棒グラフで範囲を選択できます。ログは読み取るだけです。（[1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84)）
- **イベントの解説**：イベントを選択すると、本文、フィールド、XML、エラー コードの意味を表示します。セキュリティ ログのアカウントと接続元アドレスは、表示を選ぶまで隠します。（[7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0)）
- **リアルタイムとログ ファイル**：新しいイベントをリアルタイムで表示します。保存した `.evtx` ファイル、Windows のセットアップ ログ、テキスト ログを開き、イベントを CSV または `.evtx` で保存します。（[ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43)、[5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986)、[4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54)）
- **関連ログを表示**：サービス、プロセス、セキュリティ点検の項目から、関連するイベントを直接開きます。（[1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0)）
- **セキュリティ点検ページ**：KISA 2026 の基準に基づき、Windows サーバーの 64 項目または PC の 18 項目を確認します。設定は読み取るだけです。管理者権限が必要な場合は、GoodGood を再起動して点検を続けます。（[85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4)、[637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd)）
- **証跡を保存**：点検結果を、項目ごとの画像、Windows の設定画面、関連ログの要約、HTML と CSV のレポート、SHA-256 の一覧として保存します。画像にはコンピューター名と時刻をタイトル バーまたは透かしで表示します。（[d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988)、[a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2)、[576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09)、[3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d)）
- **トラフィック表示**：接続ページで、GoodGood のプロキシを経由した HTTP、HTTPS、WebSocket の要求と応答を確認し、HAR で書き出します。接続の一覧にフィルターと詳細を追加しました。（[0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a)）
- **コマンド ライン**：`goodgood.exe --cli` により、画面のないサーバーでシステムの要約、プロセス、サービス、接続、スタートアップ アプリ、セキュリティ点検を利用できます。（[0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a)）
- **コンテナー ページ**：Docker コンテナーの状態と使用量を読み取り専用で表示します。このページは設定で有効にします。（[66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9)）
- **プロセスを検査**：プロセスのスレッド、ハンドル、モジュール、メモリを確認できます。（[6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b)）
- **アプリごとのルール**：ルールでプロセッサ アフィニティ、コアの予約、電源プラン、スリープの防止を選択できます。アプリを終了すると、電源プランは元に戻ります。（[4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c)、[b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889)）
- **ルールのプレビューとイベント**：ルールを適用する前に結果を確認し、適用した記録を表示します。アプリは、インストール済みのプログラム、ファイル、フォルダーから選択できます。（[681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373)、[609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6)）
- **検索条件**：プロセス、サービス、接続などの一覧を、フィールド、サイズの単位、範囲で絞り込みます。条件は and、or、かっこでつなげます。（[5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f)、[3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266)）
- **コピー**：「その他の操作」メニューから、表示中の一覧を表としてコピーします。行のメニューから、名前、パス、コマンド ラインなどをコピーします。（[a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e)、[c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16)）
- **新しいアイコン**：アプリのアイコンとロゴを変更しました。通知領域のアイコンの既定値は新しいロゴです。以前に選択したスタイルは維持されます。（[5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d)、[78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41)）
- **設定ページ**：幅の広いウィンドウでは、設定のカードを 2 列で表示します。（[10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749)）

### 修正

- **ディスクの詳細**：ディスクの読み取り中にシステムが異常終了した場合、次回の起動から自動読み取りを停止します。「再読み取り」を選択すると、もう一度読み取ります。（[1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5)）
- **ヒント**：折りたたんだヒントは、再起動後に表示されなくなりました。（[15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1)）

### 既知の制限

- **脆弱性の対処**：このバージョンは点検と証跡の保存だけに対応します。設定を変更して対処する機能は含まれていません。
- **Windows Server**：セキュリティ点検とログ ページは、Windows 11 でのみテストしました。Windows Server とドメイン環境では、まだテストしていません。
- **WSL の Docker**：WSL 内で動作する Docker エンジンは表示しません。

## 2026.11.0 - 2026-11-20

### 互換性のない変更

- 識別子が `dev.goodgood.taskmanager` に変わり、以前のバージョンの設定・履歴・キャッシュは読み込まれません。（[95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275)）
- ライセンスが AGPL-3.0-or-later から Apache-2.0 に変わり、winget パッケージ識別子は acc0mplish.GoodGood になります。（[d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2)）

### 新機能

- プロジェクト名を GoodGood に変更し、韓国語を原文言語としました（[95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275)）
- Apache License 2.0 として再ライセンスし、リポジトリのアドレスを acc0mplish に移しました（[d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2)）
- スクロールバーを Windows 11 のオーバーレイ式で自動的に隠します（[baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2)）
- リリース バージョンを YYYY.MM.N 方式に変更しました（[d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88)）

### 修正

- スポンサー一覧が空でも Web サイトがビルドされるようにしました（[f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d)）
