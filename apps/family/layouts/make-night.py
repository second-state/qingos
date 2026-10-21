#!/usr/bin/env python3
"""夜里那份设计稿：从白天的按颜色表换出来（底变深、字变暖白、卡和按钮压深、照片调暗）。白天的改了，重跑一遍。

  python3 -I apps/family/layouts/make-night.py
设计图没有夜里那张（设计站上只是整张压暗），这份是照设计稿的深色 #111512 自己定的，dragon 看过再改。
"""
import os, re

HERE = os.path.dirname(os.path.abspath(__file__))

COMMON = {
    # 柔光在深底上不要。
    '"#FFFFFFB0"': '"#00000000"', '"#FFFFFF99"': '"#00000000"', '"#FFFFFF90"': '"#00000000"', '"#FFFFFF80"': '"#00000000"',
}

PLANS = {
    "clock-hub": {
        '"#F4F1E9"': '"#111512"',
        '"#2A1E16"': '"#ECE4D6"', '"#2C221B"': '"#ECE4D6"', '"#3B362F"': '"#CFC6B8"', '"#8F877B"': '"#8A8276"',
        '"#6F675C"': '"#7D766B"', '"#7F8B70"': '"#A3B192"', '"#ABA195"': '"#7E776C"', '"#5A4A3E"': '"#CDBCAB"',
        '"#CFC7BA"': '"#3A362F"',
        '"linear(90, #D8CCBC 0, #E2D7C8 0.8, #E2D7C800 1)"': '"linear(90, #3A342D 0, #3A342D 0.8, #3A342D00 1)"',
        '"linear(110, #F9EDE1 0, #F6E5D5 1)"': '"linear(110, #262019 0, #211C17 1)"', '"#E6D3C2"': '"#3D342C"',
        '"#C8A78A30"': '"#00000060"', '"#9AA08A30"': '"#00000060"', '"#B89A7E30"': '"#00000060"',
        '"linear(110, #D2D7C3 0, #D9DDCA 1)"': '"linear(110, #232A1E 0, #1F261B 1)"', '"#B9C0A9"': '"#39432F"', '"#2F3D27"': '"#C6D1B6"',
        '"linear(110, #EFDBC7 0, #E4CBB1 1)"': '"linear(110, #30251D 0, #2A2019 1)"', '"#D7BEA6"': '"#4A3A2E"', '"#6B4030"': '"#E2C3A8"',
        'asset:icon-weather-{weather:now.icon}.png': 'asset:icon-weather-night-{weather:now.icon}.png',
        'asset:icon-calendar-green.png': 'asset:icon-calendar-sage.png', 'asset:icon-chevron-green.png': 'asset:icon-chevron-sage.png',
        'asset:icon-people-brown.png': 'asset:icon-people-tan.png', 'asset:icon-chevron-brown.png': 'asset:icon-chevron-tan.png',
        'image = "{photo}"\nradius = 16': 'image = "{photo}"\nradius = 16\nopacity = 0.72',
        'image = "asset:icon-pill-disc.png"': 'image = "asset:icon-pill-disc.png"\nopacity = 0.8',
        '"#FFFDF8"': '"#1E1B17"', '"#1D1C19"': '"#EFE7DA"', '"#6E675F"': '"#A79E92"', '"#F0E8DE"': '"#2C2620"', '"#2C2620"': '"#E6DCCD"', '"#E3D7C9"': '"#433A31"',
    },
    "family-photo": {
        # 照片整体压暗：照片后面加一层。
        'soften = [["left", 0.48, 16], ["bottom", 0.26, 12]]': 'soften = [["left", 0.48, 16], ["bottom", 0.26, 12]]\n\n[[item]]\nat = [0, 0, 1280, 800]\nfill = "#0A080690"',
        '"#E6E1D9"': '"#3A332C"',
        '"#FFFDF8"': '"#1E1B17"', '"#1D1C19"': '"#EFE7DA"', '"#6E675F"': '"#A79E92"', '"#F0E8DE"': '"#2C2620"', '"#2C2620"': '"#E6DCCD"', '"#E3D7C9"': '"#433A31"',
    },
    "lunar-calendar": {
        'background = "asset:backdrop-lunar.jpg"': 'background = "asset:backdrop-lunar.jpg"\n\n[[item]]\nat = [0, 0, 1280, 800]\nfill = "#0E0C0AC4"',
        '"#2E2925"': '"#E9E1D3"', '"#2C2724"': '"#ECE4D6"', '"#A33B2B"': '"#D47A62"', '"#B04A3A"': '"#D9826B"',
        '"#857D73"': '"#9C9488"', '"#A39A8F"': '"#8D857A"', '"#A39C93"': '"#8D857A"', '"#8A837B"': '"#A79F94"', '"#5E5750"': '"#A79F94"', '"#7E766D"': '"#8F877C"',
        '"#CFC6BA"': '"#3E3832"', '"#CBC1B4"': '"#3E3832"', '"#B9B0A4"': '"#4A433B"', '"#E2D6CC"': '"#3E3730"', '"#EDE5DC"': '"#332D27"', '"#E6DDD3"': '"#3A332C"', '"#C9C3BD"': '"#6A645D"',
        '"#FFFDF9C8"': '"#211C18D8"', '"#B4A49030"': '"#00000060"', '"#8C7A6430"': '"#00000060"',
        '"#F2DAD6"': '"#4A2A24"', '"#E2E9DA"': '"#2E3A28"', '"#DCE4EF"': '"#26303F"', '"#4D6B3E"': '"#A9C49A"', '"#3F5578"': '"#A5B8DA"',
        '"linear(110, #B85B4C 0, #A94B3D 1)"': '"linear(110, #8E4134 0, #82392D 1)"', '"#8A3A2E40"': '"#00000070"',
        '"linear(110, #F0E3D2 0, #E8D7C2 1)"': '"linear(110, #2F2720 0, #29221C 1)"', '"#B8A08440"': '"#00000070"', '"#3A302A"': '"#E8D9C6"',
        'asset:icon-people-red.png': 'asset:icon-people-tan.png', 'asset:icon-chevron-red.png': 'asset:icon-chevron-tan.png',
        'image = "{photo}"\nradius = 16': 'image = "{photo}"\nradius = 16\nopacity = 0.72',
        '"#FFFDF8"': '"#1E1B17"', '"#1D1C19"': '"#EFE7DA"', '"#6E675F"': '"#A79E92"', '"#F0E8DE"': '"#2C2620"', '"#2C2620"': '"#E6DCCD"', '"#E3D7C9"': '"#433A31"',
    },
}

for name, plan in PLANS.items():
    text = open(os.path.join(HERE, name + ".toml"), encoding="utf-8").read()
    text = re.sub(r'^night = .*\n', '', text, flags=re.M)
    head = "# 夜里的%s：make-night.py 从 %s.toml 换出来的，别手改。\n" % (name, name)
    # 一次换完：同一个颜色在表里只出现一次，先换的结果不会被后面的再换。
    table = {**COMMON, **plan}
    pat = re.compile("|".join(re.escape(k) for k in sorted(table, key=len, reverse=True)))
    text = pat.sub(lambda m: table[m.group(0)], text)
    open(os.path.join(HERE, name + "-night.toml"), "w", encoding="utf-8").write(head + text)
    print(name + "-night.toml")
