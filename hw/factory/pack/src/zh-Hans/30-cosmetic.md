---
title: 外观标准
---

::: {.text #zones}
## 首批的区域划分

没有外壳，用户能看到整块主板。**A 区包括主板的正面和背面、屏幕、按键和滚轮。** **B 区是主板的两条侧边和带 USB-C 接口的一端**，用户只能从侧面看到。**C 区是带底部触点的底边。**以下每条限度都注明区域，大多数是 A 区的限度。先在 30 cm 处看到缺陷，再用缺陷卡测量。
:::

:::: {.criterion #wires class=2 zone=A}
## 电池与喇叭引线

::: {.limit}
每根引线沿路径离板面不超过 1.5 mm，不跨过任何元件、脚垫、测试点或孔。插头插到底，缝隙 0 mm。
:::

::: {.target scene=wires-target}
短、平、在路径内，插头到底。
:::

::: {.acceptable scene=wires-acceptable}
引线离板面最多 1.5 mm，但仍在路径内、不跨过任何东西。可以出货。
:::

::: {.defect scene=wires-defect}
引线绕到脚垫外面，越过了主板边缘。会被勾住、磨破，并把插头拉松。
:::
::::

:::: {.criterion #cell class=2 zone=A}
## 电池位置

::: {.limit}
电池在角标内，偏移不超过 0.5 mm，旋转不超过 1°。背胶露出电池边缘 0 mm。
:::

::: {.target scene=cell-target}
在角标内摆正。
:::

::: {.acceptable scene=cell-acceptable}
向一侧偏 0.5 mm，仍在角标内。可以出货。
:::

::: {.defect scene=cell-defect}
偏移 2.5 mm 并旋转 4°：压到角标，靠近脚垫。返工：撕下电池，换新背胶。旧背胶不能再用。
:::
::::

:::: {.criterion #key class=2 zone=A}
## 按键开关

::: {.limit}
每个开关平贴：顶面一侧比另一侧最多高 0.2 mm（约 2°），与相邻按键的高度差在 0.2 mm 以内。
:::

::: {.target scene=key-target}
平贴，与同排按键齐平。
:::

::: {.acceptable scene=key-acceptable}
倾斜约 2°，即开关两侧相差 0.2 mm，只有从侧面才看得出。功能正常。可以出货。
:::

::: {.defect scene=key-defect}
倾斜 8°：一侧离开焊盘。判不合格。即使今天工位测试通过，焊点以后也会开裂。
:::
::::

:::: {.criterion #click class=2 zone=A}
## 按键手感（每个键都要按）

::: {.limit}
用指尖垂直按下每个键。黄铜按钮高出黑色本体 0.6 mm（±0.1 mm），居中偏差在 0.2 mm 以内。按下行程约 0.25 mm，有一声清脆的"咔"，松手立即回弹。不允许卡住、发软、连击或有摩擦感。拿不准时，与标准样机的手感对比。
:::

::: {.target scene=click-target}
居中、凸出，一声清脆的"咔"，立即回弹。
:::

::: {.acceptable scene=click-acceptable}
按钮在本体中偏离中心 0.15 mm，但手感和回弹与标准样机一样。可以出货。
:::

::: {.defect scene=click-defect}
按钮陷进本体里，没有"咔"声：按键卡住了。判不合格（工位测试之后才卡住的按键，工位可能没有发现）。
:::
::::

:::: {.criterion #wheel class=2 zone=A}
## 滚轮

::: {.limit}
每个滚轮都与主板垂直，倾斜不超过 2°，与主板边缘的间隙均匀，差别在 0.2 mm 以内。正反方向都能顺畅转满一圈，每圈 15 个均匀的档位：没有摩擦，没有跳档或重档，摸不到晃动。
:::

::: {.target scene=wheel-target}
与主板垂直，间隙均匀，转动顺畅，档位均匀。
:::

::: {.acceptable scene=wheel-acceptable}
倾斜约 2°，只有从侧面才看得出。转动顺畅，档位均匀。可以出货。
:::

::: {.defect scene=wheel-defect}
倾斜约 9°，一侧离开主板：焊点开裂，滚轮有摩擦。判不合格。
:::
::::

:::: {.criterion #usb class=2 zone=B}
## USB-C 接口

::: {.limit}
接口平贴主板，与板边垂直：倾斜不超过 2°，两侧伸出板边的长度一致，差别在 0.2 mm 以内。在灯光下正视接口内部：没有异物、助焊剂或弯曲的触点。四个固定脚都焊好，没有连锡、没有锡珠。C 型插头正反两面插拔都顺畅，有明确的到位感。
:::

::: {.target scene=usb-target}
平贴、端正，内部干净。
:::

::: {.acceptable scene=usb-acceptable}
倾斜约 1.5°，只有沿板边看过去才看得出。插头正反都能顺畅插入。可以出货。
:::

::: {.defect scene=usb-defect}
倾斜约 7°：后面的固定脚已离开焊盘。使用中接口会脱落。判不合格。
:::
::::

:::: {.criterion #square class=2 zone=B}
## 在板上转歪：USB-C 接口和滚轮

::: {.limit}
从背面正上方看。USB-C 接口与板边垂直：转角不超过 1°，即在 9 mm 宽的接口面上差 0.15 mm。滚轮可以多转一些，不超过 3°：滚轮是圆的，小的转角只会移动它的底座，它仍然不碰板边，手感均匀。接口要求更严，因为插头、测试台的线缆以及以后外壳的开孔都要和它对齐；接口转歪，每次插拔都会拉扯插头和焊点。
:::

::: {.target scene=square-target}
接口和滚轮都与板边垂直。
:::

::: {.acceptable scene=square-acceptable}
接口转约 0.7°，滚轮转约 2.5°：都在限度以内。可以出货。
:::

::: {.defect scene=square-defect}
接口转约 3°：一侧伸出板边比另一侧多，插头斜着插入。判不合格，即使旁边的滚轮（转约 2.5°）可以通过。
:::
::::

:::: {.criterion #screen class=2 zone=A}
## 屏幕表面

::: {.limit}
在 30 cm 处看到的屏幕表面划痕：允许 0 mm。保护膜或前膜下面不允许有灰尘、头发或纤维。保护膜表面的灰尘不算缺陷：在离子风扇前吹掉即可。
:::

::: {.target scene=screen-target}
干净，没有痕迹。
:::

::: {.acceptable scene=screen-acceptable}
保护膜表面有一粒灰尘，吹气时会动。在离子风扇前吹掉，再看一次，可以出货。
:::

::: {.defect scene=screen-defect}
表面有划痕。不论长短，判不合格。如果拿不准划痕在膜上还是膜下，放入待定托盘。
:::
::::

:::: {.criterion #ink class=2 zone=A}
## 丝印：污迹与多余油墨

::: {.limit}
在 30 cm 处看不到任何污迹或多余油墨。用缺陷卡测量：比卡上 0.1 mm 点还小的痕迹可以接受，每面最多 1 处。更大的痕迹，或同一面上第二处小痕迹，判为不良。
:::

::: {.target scene=ink-target}
紫色和白色都干净，中间没有多余的东西。
:::

::: {.acceptable scene=ink-acceptable}
一粒比缺陷卡 0.1 mm 点还小的油墨点，只有用放大镜才找得到，不算缺陷。可以出货。
:::

::: {.defect scene=ink-defect}
紫色板面上约 1 mm 的油墨污迹，在 30 cm 处一眼就能看到。判不合格。
:::
::::

:::: {.criterion #lines class=2 zone=A}
## 丝印：细线（按键分组的外框线）

::: {.limit}
每条线都必须连续。线宽可以变细，但不得小于原宽度的一半，且变细部分的长度不超过 1.5 mm。任何断线（紫色横穿整条线），不论多短，都是缺陷。
:::

::: {.target scene=lines-target}
线宽均匀，边缘清晰，没有断开。
:::

::: {.acceptable scene=lines-acceptable}
线在约 1 mm 的长度内变细到约一半宽度，但白色仍然连续。可以出货，并计数：同一批出现多处，说明网版在磨损。
:::

::: {.defect scene=lines-defect}
断线：紫色横穿整条线，外框断开。判不合格。
:::
::::

:::: {.criterion #legend class=2 zone=A}
## 丝印：字符（按键上的数字和文字）

::: {.limit}
每个字符都完整，在 30 cm 处一眼就能认出：笔画没有缺失或断开，字符内的空心部分（0、4、6、8、9、A、R 的孔）没有被填满或封闭，两个字符之间没有油墨连接。小于 0.1 mm 的边缘毛刺不算。
:::

::: {.target scene=legend-target}
每个数字都清晰，空心部分完整。
:::

::: {.acceptable scene=legend-acceptable}
8 的边缘有一个小于 0.1 mm 的白色小凸起，一眼看去仍然是 8。可以出货。
:::

::: {.defect scene=legend-defect}
白色油墨盖住了 8 的上半部分：上面的孔没了，可能被看成 9 或 0。会被认错的按键一律是缺陷。判不合格。
:::
::::

:::: {.criterion #pad class=2 zone=A}
## 丝印：白色数字键区

::: {.limit}
大面积白色会暴露所有瑕疵，所以单独规定限度。针孔（透出紫色）：每个键区最多 2 个，每个小于 0.15 mm，字符内不允许有。覆盖：在 30 cm 处看不到紫色透底、斑驳或条纹。污渍：白色上不允许有任何大小的灰色、褐色或指纹痕迹。边缘：毛刺小于 0.1 mm。
:::

::: {.target scene=pad-target}
白色实在、均匀，边缘干净。
:::

::: {.acceptable scene=pad-acceptable}
一个键区上有两个小于 0.15 mm 的针孔，远离数字，只有专门去找才看得到。可以出货，并计数。
:::

::: {.defect scene=pad-defect}
一簇针孔（三个，其中一个大于 0.15 mm）以及白色上的一块灰色污渍。判不合格。如果污渍能用干的无尘布擦掉，擦干净后再看一次；不要用任何溶剂擦油墨。
:::
::::

:::: {.criterion #register class=2 zone=A}
## 丝印：套位（油墨在板上的位置）

::: {.limit}
白色油墨偏离位置不超过 0.2 mm：每个开关都在键区开口的中间，开关与油墨之间的间隙四周均匀，差别在 0.2 mm 以内。
:::

::: {.target scene=register-target}
每个开关都在开口的正中间。
:::

::: {.acceptable scene=register-acceptable}
油墨偏向一侧 0.2 mm，只有仔细看才看得出。可以出货。
:::

::: {.defect scene=register-defect}
油墨偏移约 0.8 mm：开关周围的开口明显不对称，整块板看起来是歪的。该印刷批次的主板判不合格，并通知 PCB 厂。
:::
::::

:::: {.criterion #flux class=2 zone=A}
## 助焊剂与残留物

::: {.limit}
在 30 cm 处看不到任何残留：没有琥珀色膜、白色结晶或胶块。只有在灯下倾斜主板时才看得到的、元件焊盘范围内的透明薄膜，可以接受。
:::

::: {.target scene=flux-target}
焊点干净，没有残留。
:::

::: {.acceptable scene=flux-acceptable}
某个芯片引脚处有一层透明薄膜，只有倾斜主板才看得到。可以出货，并计数。
:::

::: {.defect scene=flux-defect}
芯片旁边和上面有琥珀色胶块，一眼就能看到。判不合格。组长要通知 SMT 产线，因为整批可能都有。
:::
::::
