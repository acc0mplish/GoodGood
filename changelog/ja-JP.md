# 更新履歴

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · **日本語** · [Français](fr-FR.md) · [Русский](ru-RU.md)

GoodGood の各バージョンにおける、利用者向けの変更内容です。バージョン番号は、年と月、その月のリリース順を付けた 2026.11.0 形式に従います。このファイルは[韓国語の更新履歴](ko-KR.md)を翻訳したもので、各項目が原文に対応しています。

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### 新機能

- **デバイスページ**： 接続されたデバイス、ドライバーの問題、マザーボード・BIOS・CPU・メモリーモジュールの情報を種類別に表示し、USB と PCIe の現在の速度と対応速度を比較して遅い接続を判定します。項目の絞り込みと並べ替え、デバイスマネージャーの起動、ハードウェア ID のコピーができます。（[#35](https://github.com/acc0mplish/GoodGood/issues/35)、[#36](https://github.com/acc0mplish/GoodGood/issues/36)、[#37](https://github.com/acc0mplish/GoodGood/issues/37)、[#38](https://github.com/acc0mplish/GoodGood/issues/38)）
- **デバイスの接続構造と記録**： コントローラー、ハブ、ポート、デバイスをツリーで表示し、空き USB ポートと外部ストレージの接続切断記録を表示します。切断記録は設定で有効にし、30 日後に削除され、パフォーマンスとログのページで同じデバイスへ移動できます。（[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **デバイス一覧の保存**： デバイス一覧を CSV と HTML に保存し、画面のないサーバーでも `--cli devices` で同じ一覧を出力・保存します。シリアル番号、Bluetooth アドレス、コンピューター名、ユーザーが付けた名前は既定では含めません。（[#39](https://github.com/acc0mplish/GoodGood/issues/39)）
- **セキュリティ点検の対応**： セキュリティ点検の項目一覧のメニューと詳細から、その項目だけを選んだ対応確認ウィンドウを開いて適用・取り消しができます。対応機能は配布ビルドに既定で含まれます。手動確認の項目も警告を確認してから対応できます。（[#34](https://github.com/acc0mplish/GoodGood/issues/34)、[#43](https://github.com/acc0mplish/GoodGood/issues/43)）
- **設定のエクスポートとインポート**： 変更した設定と画面構成を `.json` ファイルでエクスポート・インポートし、コマンドラインからも使えます。インポートを終えると現在の画面にすぐ反映されます。（[#18](https://github.com/acc0mplish/GoodGood/issues/18)）
- **スタートアップの拡張**： 予約済みタスクと RunOnce、Winlogon、AppInit_DLLs、イメージ実行オプションなどの高度な自動実行の場所を読み取り専用で表示します。（[#20](https://github.com/acc0mplish/GoodGood/issues/20)、[#32](https://github.com/acc0mplish/GoodGood/issues/32)）
- **履歴の管理**： 選んだ期間のシステムとプロセスの履歴を CSV 二つにエクスポートし、過去の日付の履歴ファイルをバックグラウンドで圧縮してディスク使用量を減らします。（[#21](https://github.com/acc0mplish/GoodGood/issues/21)、[#33](https://github.com/acc0mplish/GoodGood/issues/33)）
- **プロセスの署名とメモリーダンプ**： 実行ファイルのデジタル署名の状態をプロセスの表と詳細に表示し、プロセスのメモリーダンプを作成・保存できます。（[#19](https://github.com/acc0mplish/GoodGood/issues/19)、[#22](https://github.com/acc0mplish/GoodGood/issues/22)）
- **サービスとネットワークの情報**： サービスのページでカーネルドライバーを区別して表示し、ネットワークの詳細にサブネット接頭辞長、既定のゲートウェイ、DNS サーバーを表示します。iSCSI ディスクの接続方式も正しく表示します。（[#23](https://github.com/acc0mplish/GoodGood/issues/23)、[#30](https://github.com/acc0mplish/GoodGood/issues/30)、[#31](https://github.com/acc0mplish/GoodGood/issues/31)）
- **スリープ中の収集**： Modern Standby 中は収集を止め、戻るとすぐに再開します。リモートデスクトップのセッションでは止めません。（[#17](https://github.com/acc0mplish/GoodGood/issues/17)）
- **設定と案内文**： 広いウィンドウでは設定カードを二列に並べ、長い案内文を短くして詳しい説明はツールチップに移しました。（[#1](https://github.com/acc0mplish/GoodGood/issues/1)、[#2](https://github.com/acc0mplish/GoodGood/issues/2)）

- **点検レポートの形式**：セキュリティ点検の結果を HTML、JSON、CSV、PDF、HWPX、XLSX の六形式で保存し、プリンターで印刷します。項目ごとの証拠画像と添付・撮影した画面をレポートに含めることができ、文書は HTML レポートと同じ色と構成を使います。設定の「フォント」で Pretendard または Freesentation を選ぶと、画面とレポートに同じフォントが使われます。
### 修正

- **画面の移動**： セキュリティ点検の項目表示に概要へ戻るボタンを追加し、ログで項目を開いた後も表示切替で主画面へ戻れるようにしました。（[#41](https://github.com/acc0mplish/GoodGood/issues/41)、[#42](https://github.com/acc0mplish/GoodGood/issues/42)）
- **権限のあるサービス**： サービスの呼び出し元の確認と、後片付け・復旧の処理を強化しました。（[#10](https://github.com/acc0mplish/GoodGood/issues/10)）
- **カーネルセンサー**： 一部のマザーボードでセンサー検出中にシステム全体が止まる問題と、AMD SMU センサー表の大きさの問題を修正しました。（[#5](https://github.com/acc0mplish/GoodGood/issues/5)、[#11](https://github.com/acc0mplish/GoodGood/issues/11)）
- **応答しないディスク**： 応答しないディスクが一つあると収集全体が止まる問題を修正しました。（[#8](https://github.com/acc0mplish/GoodGood/issues/8)）
- **ウィンドウと終了**： ウィンドウを開いたまま終了すると応答なしになる問題、画面管理者が停止している間にハンドルが増える問題、ファイルダイアログが見えず主ウィンドウが固まる問題を修正しました。（[#7](https://github.com/acc0mplish/GoodGood/issues/7)、[#24](https://github.com/acc0mplish/GoodGood/issues/24)、[#25](https://github.com/acc0mplish/GoodGood/issues/25)）
- **管理者権限の起動と非対話セッション**： ウィンドウを開けないセッションで異常終了する問題と、管理者権限で新しいタスクを実行するときにフォルダーや文書を開けない問題を修正しました。（[#6](https://github.com/acc0mplish/GoodGood/issues/6)、[#15](https://github.com/acc0mplish/GoodGood/issues/15)）
- **サービスの自動再起動**： サービスが予期せず終了したときに自動で再起動し、更新や削除の間は古いサービスが復活しないようにしました。（[#16](https://github.com/acc0mplish/GoodGood/issues/16)）
- **複数ユーザーのプロセス別ネットワーク収集**： 複数のユーザーが管理者権限で実行したときに、プロセス別のネットワーク収集が互いに途切れる問題を修正しました。（[#14](https://github.com/acc0mplish/GoodGood/issues/14)）
- **スタートアップの表示**： 非常に長い項目の後ろが見えなくなる問題と、大きな値や長いコマンドパスが切れる問題を修正しました。（[#12](https://github.com/acc0mplish/GoodGood/issues/12)）
- **診断ログと設定ファイルの個人情報**： 診断ログのパスと設定のエクスポート・インポートファイルに、アカウント名、コンピューター名、デバイスのシリアル番号が残らないようにしました。（[#13](https://github.com/acc0mplish/GoodGood/issues/13)、[#18](https://github.com/acc0mplish/GoodGood/issues/18)）
- **ハードウェアの表示**： 一部の NVMe と SATA ディスクで温度が表示されない問題と、停止したグラフィックカードのファンを 0 RPM と表示する問題を修正しました。（[#27](https://github.com/acc0mplish/GoodGood/issues/27)、[#28](https://github.com/acc0mplish/GoodGood/issues/28)、[#29](https://github.com/acc0mplish/GoodGood/issues/29)）
- **プロセスのネットワーク状態**： プロセス別のネットワーク収集が失敗したときに理由を画面に表示し、トレースセッションの空きができると収集を再開します。（[#26](https://github.com/acc0mplish/GoodGood/issues/26)）
- **デバイス一覧の保存**： 画面と保存・コマンドライン出力のデバイスグループと件数を合わせ、保存ファイルに読み取り時刻と Bluetooth モデルを残し、仮想マシンではメモリー速度を判定しません。（[#36](https://github.com/acc0mplish/GoodGood/issues/36)、[#37](https://github.com/acc0mplish/GoodGood/issues/37)、[#39](https://github.com/acc0mplish/GoodGood/issues/39)、[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **設定のインポート、スタートアップ、履歴のエクスポート**： 設定のインポート結果を現在の画面にすぐ反映し、スタートアップの取得がネットワークパスで制限時間を超えないようにし、履歴エクスポートの二つのファイルを一緒に置き換えます。（[#18](https://github.com/acc0mplish/GoodGood/issues/18)、[#20](https://github.com/acc0mplish/GoodGood/issues/20)、[#32](https://github.com/acc0mplish/GoodGood/issues/32)、[#33](https://github.com/acc0mplish/GoodGood/issues/33)）
- **依存関係のセキュリティ**： セキュリティ勧告のあった heapless、serde_json、url を修正済みのバージョンに上げました。（[#9](https://github.com/acc0mplish/GoodGood/issues/9)）
- **点検画面の証跡**：PC-06、PC-07、PC-09、PC-10、PC-13、PC-14、PC-17 の Windows 画面を自動で撮影し、一覧で選んだ行が中央に来るようにします。
- **アップデート**: アップデートの確認とダウンロードは GitHub に直接接続して行い、高速化プロキシの設定を削除しました。アップデート情報が見つからない場合は、HTTP エラーではなく案内文を表示します。
- **トラフィックプロキシのポート**: ポート欄にアドレス（`127.0.0.1:8080`）や以前に保存された値が入っていてもポートを正しく読み取って動作し、既定のポートを 4663 に変更しました。1〜65535 の任意のポートを使用できます。

### 既知の制限

- **脆弱性への対応**： 対応機能はセキュリティ設定の変更と取り消しだけで、Windows 更新のインストールは含みません。実際のサーバーや仮想マシンで値を書き換えて元に戻す試験はまだ行っていません。（[#34](https://github.com/acc0mplish/GoodGood/issues/34)）
- **デバイスページ**： 実際のデバイスの接続・取り外し通知、スリープや取り外し後の切断記録、仮想マシンやさまざまなハードウェアでの速度判定は実機で確認する必要があります。（[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **Windows Server**： セキュリティ点検、ログ、デバイスのページは Windows 11 でしか試験しておらず、Windows Server とドメイン環境ではまだ試験していません。
- **WSL の Docker**： WSL の中で動く Docker エンジンは表示しません。

## 2026.12.1 - 2026-12-27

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

### 既知の制限

- **脆弱性の対処**：このバージョンは点検と証跡の保存だけに対応します。設定を変更して対処する機能は含まれていません。
- **Windows Server**：セキュリティ点検とログ ページは、Windows 11 でのみテストしました。Windows Server とドメイン環境では、まだテストしていません。
- **WSL の Docker**：WSL 内で動作する Docker エンジンは表示しません。

### その他

- **原版とライセンス**：GoodGood は [Argus](https://github.com/Ray-lea/Argus) をもとにした改変版です。原版と同じ AGPL-3.0-or-later ライセンスで配布します。
