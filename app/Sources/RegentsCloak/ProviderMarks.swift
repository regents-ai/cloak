import SwiftUI

/// Provider and network marks parsed from compact SVG commands (M, L, H, V, C, Z).
struct BrandMark: Shape {
    let outlines: [String]; let box: CGSize; var origin: CGPoint = .zero

    static let boundless = BrandMark(outlines: [
        "M55.9661 122.74C105.006 91.6142 170.953 105.998 219.334 130.138C245.394 143.142 269.246 159.267 291.515 177.932C254.427 160.141 215.636 144.803 173.846 146.054C152.492 147.086 134.815 156.423 131.243 178.414C129.586 188.612 131.07 198.526 133.652 208.282C140.707 234.956 159.304 269.077 175.459 291.316L186.927 307.108C208.129 336.302 233.016 362.212 260.481 385.829C293.293 414.041 331.744 437.021 374.804 446.523C428.665 458.407 484.762 442.444 516.595 394.814C523.489 384.501 528.346 374.118 533.192 362.275C534.943 375.024 535.795 387.671 534.018 400.843C529.874 431.632 511.107 460.181 485.815 479.047C467.469 492.728 446.617 501.581 424.312 506.442C346.86 523.323 261.301 490.716 196.722 451.3C175.107 438.109 154.988 423.757 135.851 407.281C105.186 380.874 77.7052 351.53 54.9108 318.148C33.7289 287.127 14.843 248.948 12.5502 210.862C10.426 175.606 25.1856 142.278 55.9661 122.74ZM102.604 151.823C66.4523 164.559 52.2959 192.689 60.216 229.083C67.3155 261.698 86.5295 293.72 106.757 320.122C151.71 378.791 215.458 428.135 284.88 456.558C286.465 457.208 288.623 455.916 289.016 455.055C289.409 454.194 289.211 451.794 288.329 451.247C228.942 414.448 177.897 369.798 138.358 312.184C117.684 282.06 99.9723 248.94 93.113 212.727C89.2096 192.123 90.3014 170.221 102.604 151.823Z",
        "M73.1511 16.0515C114.648 -2.06201 160.812 -3.64356 204.194 5.3295C231.545 10.9876 257.1 19.3091 282.475 30.4655C314.871 44.7061 345.575 61.4151 373.885 82.417C392.863 96.5004 410.136 111.821 427.097 128.192C464.073 163.883 500.496 211.167 516.584 260.357C526.079 289.391 527.662 323.354 514.147 351.846C501.795 377.891 478.647 396.804 451.077 404.945C395.01 421.499 331.701 395.204 286.124 364.038C270.887 353.34 256.662 342.401 242.636 329.66C274.85 345.364 306.456 360.365 342.15 363.394C359.136 364.837 377.757 362.436 388.948 348.833C402.486 332.376 400.624 309.642 395.397 290.033C386.304 255.896 366.091 221.188 344.698 193.259C327.353 170.611 308.129 150.212 286.338 131.699C259.831 109.184 230.28 91.0555 197.505 78.583C160.824 64.6278 118.458 58.2813 80.0496 70.6508C51.6501 79.7965 27.8247 98.7641 13.1506 124.701C9.31342 131.482 6.69038 137.613 3.24451 145.255L1.41311 134.944C-5.2781 97.2572 12.3117 58.2347 43.1983 34.1713C52.6468 26.8105 62.1696 20.8451 73.1511 16.0515ZM249.504 55.1847C247.982 54.5921 245.876 55.4397 245.215 56.4913C244.609 57.4604 245.134 59.8681 246.356 60.5912C264.262 71.1805 281.328 81.9404 298.336 93.9205L329.401 118.067C360.89 144.562 387.858 175.356 408.807 210.836C427.051 241.74 440.919 279.207 438.698 315.847C437.568 334.468 431.257 351.421 419.65 366.716C433.389 364.548 445.409 359.583 456.073 351.232L458.06 349.552C467.752 341.009 473.694 330.462 476.769 318.16C482.157 293.134 474.082 266.201 463.234 243.738C456.004 228.767 448.165 214.671 437.87 201.702L414.023 171.656C389.834 144.47 363.032 120.063 333.068 99.0095C307.154 80.8032 279.039 66.6706 249.504 55.1847Z",
    ], box: CGSize(width: 535, height: 511))
    static let tempo = BrandMark(outlines: ["M258 750L447 170L677 170L730 0L53 0L0 170L243 170L53 750Z"], box: CGSize(width: 730, height: 750))
    static let venice = BrandMark(outlines: [
        "M25.5614 59.6096C24.1058 58.5274 22.3489 57.6207 20.4061 57.0699C18.4633 56.5191 16.3346 56.3243 14.2531 56.5552C12.1716 56.7861 10.1374 57.4427 8.36251 58.4059C6.58769 59.369 5.07223 60.6388 3.88911 62.0137C2.70275 63.3858 1.66918 65.0712 0.976934 66.9682C0.284683 68.8652 -0.066254 70.9738 0.0108757 73.0666C0.0879638 75.1594 0.59312 77.2365 1.42305 79.0774C2.25301 80.9183 3.40779 82.5231 4.69195 83.8042C5.97303 85.0883 7.57779 86.2431 9.4187 87.0731C11.2596 87.903 13.3367 88.4081 15.4295 88.4852C17.5223 88.5624 19.6309 88.2114 21.5279 87.5192C23.4249 86.8269 25.1103 85.7934 26.4824 84.607C27.8573 83.4239 29.1271 81.9084 30.0903 80.1336C31.0534 78.3587 31.71 76.3245 31.9409 74.243C32.1718 72.1615 31.977 70.0328 31.4262 68.09C30.8755 66.1472 29.9687 64.3904 28.8865 62.9347L32.4611 59.3601L35.063 61.962H36.5408L38.3244 60.1784V58.7006L35.7225 56.0987L39.5 52.3212L43.2775 56.0987L40.6756 58.7006V60.1784L42.4592 61.962H43.937L46.5389 59.3601L50.1135 62.9347C49.0313 64.3904 48.1245 66.1472 47.5738 68.09C47.023 70.0328 46.8282 72.1615 47.0591 74.243C47.29 76.3245 47.9466 78.3587 48.9097 80.1336C49.8729 81.9084 51.1427 83.4239 52.5176 84.607C53.8897 85.7934 55.5751 86.8269 57.4721 87.5192C59.3691 88.2114 61.4777 88.5624 63.5705 88.4852C65.6633 88.4081 67.7403 87.903 69.5813 87.0731C71.4222 86.2431 73.027 85.0883 74.308 83.8042C75.5922 82.5231 76.747 80.9183 77.5769 79.0774C78.4069 77.2365 78.912 75.1594 78.9891 73.0666C79.0663 70.9738 78.7153 68.8652 78.0231 66.9682C77.3308 65.0712 76.2972 63.3858 75.1109 62.0137C73.9278 60.6388 72.4123 59.369 70.6374 58.4059C68.8626 57.4427 66.8284 56.7861 64.7469 56.5552C62.6654 56.3243 60.5367 56.5191 58.5939 57.0699C56.6511 57.6207 54.8942 58.5274 53.4386 59.6096L49.9305 56.0959L52.531 53.4954V52.0176L50.6837 50.1703H49.2059L46.604 52.7722L42.8251 48.9961L62.6362 29.185L70.6558 37.2045V28.8603H79L70.9804 20.8408L79 12.8212V11.3434L77.1527 9.49612H75.6749L39.5 45.671L3.32508 9.49612H1.84728L0 11.3434V12.8212L8.01957 20.8408L0 28.8603H8.34422V37.2045L16.3637 29.185L36.1749 48.9961L32.396 52.7722L29.7941 50.1703H28.3163L26.469 52.0176V53.4954L29.0695 56.0959L25.5614 59.6096ZM57.7097 77.9616C56.894 79.6349 57.0634 81.9536 58.1137 83.4906C59.0787 85.0824 61.1198 86.1956 62.9806 86.1449C64.8415 86.1956 66.8826 85.0824 67.8476 83.4906C68.8979 81.9536 69.0674 79.6349 68.2516 77.9616L68.4548 77.7428C70.1279 78.5629 72.4501 78.3968 73.9895 77.3469C75.584 76.3828 76.6997 74.3394 76.6488 72.4767C76.6997 70.6141 75.584 68.5708 73.9895 67.6066C72.4501 66.5567 70.1279 66.3906 68.4548 67.2107L68.2516 66.992C69.0674 65.3187 68.8979 62.9999 67.8476 61.463C66.8826 59.8711 64.8415 58.7579 62.9806 58.8087C61.1198 58.7579 59.0787 59.8711 58.1137 61.463C57.0634 62.9999 56.894 65.3187 57.7097 66.992L57.5066 67.2107C55.8334 66.3906 53.5112 66.5567 51.9718 67.6066C50.3773 68.5708 49.2616 70.6141 49.3126 72.4767C49.2616 74.3394 50.3773 76.3828 51.9718 77.3469C53.5112 78.3968 55.8334 78.5629 57.5066 77.7428L57.7097 77.9616ZM20.8855 83.4906C21.9358 81.9536 22.1052 79.6349 21.2895 77.9616L21.4927 77.7428C23.1658 78.5629 25.488 78.3968 27.0274 77.3469C28.6219 76.3828 29.7376 74.3394 29.6867 72.4767C29.7376 70.6141 28.6219 68.5708 27.0274 67.6066C25.488 66.5567 23.1658 66.3906 21.4927 67.2107L21.2895 66.992C22.1052 65.3187 21.9358 62.9999 20.8855 61.463C19.9205 59.8711 17.8794 58.7579 16.0185 58.8087C14.1577 58.7579 12.1166 59.8711 11.1516 61.463C10.1013 62.9999 9.93188 65.3187 10.7476 66.992L10.5445 67.2107C8.87131 66.3906 6.54913 66.5567 5.00974 67.6066C3.41523 68.5708 2.29949 70.6141 2.35045 72.4767C2.29949 74.3394 3.41523 76.3828 5.00974 77.3469C6.54913 78.3968 8.87131 78.5629 10.5445 77.7428L10.7476 77.9616C9.93188 79.6349 10.1013 81.9536 11.1516 83.4906C12.1166 85.0824 14.1577 86.1956 16.0185 86.1449C17.8794 86.1956 19.9205 85.0824 20.8855 83.4906Z",
        "M39.4736 9.49609L48.9698 0L53.6721 4.70237V20.5533L40.6492 33.5761H38.2981L25.2751 20.5533V4.70237L29.9775 0L39.4736 9.49609ZM29.9776 3.32509L38.2981 11.6456V26.926L29.9776 18.6055V3.32509ZM40.6496 11.6456L48.9702 3.32509V18.6055L40.6496 26.926V11.6456Z",
    ], box: CGSize(width: 79, height: 89))
    static let darkbloomMark = BrandMark(outlines: [
        "M94.8571 95.5122H71.1433V143.254H47.4237V0H0V191H142.286V143.254H94.8571V95.5122Z", "M166 0H142.291V47.7512H166V0Z",
        "M118.573 0L72.106 0.00501858V23.8781H94.8584L94.8571 95.5122L142.287 95.4878L142.291 47.7512L118.573 47.7362V0Z",
    ], box: CGSize(width: 166, height: 191))
    static let darkbloomWordmark = BrandMark(outlines: [
        "M1398.8 57.1577H1423.42V71.5117C1427.39 65.734 1432.08 61.2202 1437.5 57.9702C1442.91 54.7202 1449.94 53.0953 1458.6 53.0953C1468.17 53.0953 1476.01 55.3522 1482.15 59.866C1488.28 64.3799 1492.88 69.7062 1495.95 75.845C1499.56 69.8867 1504.88 64.6507 1511.92 60.1368C1518.95 55.4424 1527.25 53.0953 1536.81 53.0953C1546.74 53.0953 1555.22 54.9911 1562.25 58.7827C1569.29 62.5743 1574.61 67.9007 1578.22 74.7617C1582.01 81.6227 1583.9 89.6574 1583.9 98.8656V191.219H1558.73V102.657C1558.73 93.0879 1556.57 85.8657 1552.24 80.9908C1548.09 75.9353 1541.5 73.4075 1532.48 73.4075C1522.92 73.4075 1515.71 76.477 1510.83 82.6158C1506.14 88.7546 1503.8 97.3309 1503.8 108.345V191.219H1478.9V102.657C1478.9 96.3378 1477.91 91.0115 1475.92 86.6782C1474.12 82.345 1471.23 79.095 1467.26 76.9283C1463.3 74.5811 1458.15 73.4075 1451.84 73.4075C1445.34 73.4075 1440.02 74.9422 1435.87 78.0117C1431.9 80.9005 1428.93 84.963 1426.94 90.199C1425.14 95.2545 1424.24 101.303 1424.24 108.345V191.219H1398.8V57.1577Z",
        "M1298.36 195.281C1284.83 195.281 1272.65 192.302 1261.82 186.344C1251.18 180.205 1242.79 171.719 1236.66 160.886C1230.52 150.053 1227.45 137.775 1227.45 124.053C1227.45 110.331 1230.52 98.0531 1236.66 87.2199C1242.79 76.3867 1251.18 67.9909 1261.82 62.0327C1272.65 56.0744 1284.83 53.0953 1298.36 53.0953C1311.89 53.0953 1323.97 56.0744 1334.62 62.0327C1345.44 67.9909 1353.92 76.3867 1360.06 87.2199C1366.19 98.0531 1369.26 110.331 1369.26 124.053C1369.26 137.775 1366.19 150.053 1360.06 160.886C1353.92 171.719 1345.44 180.205 1334.62 186.344C1323.97 192.302 1311.89 195.281 1298.36 195.281ZM1298.36 174.156C1307.38 174.156 1315.22 171.99 1321.9 167.657C1328.76 163.323 1333.99 157.365 1337.6 149.782C1341.38 142.018 1343.28 133.351 1343.28 123.782C1343.28 114.213 1341.47 105.636 1337.87 98.0531C1334.26 90.4699 1329.03 84.6019 1322.17 80.4491C1315.5 76.1158 1307.56 73.9492 1298.36 73.9492C1289.15 73.9492 1281.13 76.0256 1274.27 80.1783C1267.6 84.331 1262.45 90.199 1258.85 97.7823C1255.24 105.366 1253.43 114.032 1253.43 123.782C1253.43 133.532 1255.24 142.289 1258.85 150.053C1262.63 157.636 1267.87 163.594 1274.54 167.927C1281.4 172.08 1289.34 174.156 1298.36 174.156Z",
        "M1136.48 195.281C1122.95 195.281 1110.77 192.302 1099.95 186.344C1089.3 180.205 1080.91 171.719 1074.78 160.886C1068.64 150.053 1065.58 137.775 1065.58 124.053C1065.58 110.331 1068.64 98.0531 1074.78 87.2199C1080.91 76.3867 1089.3 67.9909 1099.95 62.0327C1110.77 56.0744 1122.95 53.0953 1136.48 53.0953C1150.01 53.0953 1162.1 56.0744 1172.74 62.0327C1183.57 67.9909 1192.05 76.3867 1198.18 87.2199C1204.31 98.0531 1207.38 110.331 1207.38 124.053C1207.38 137.775 1204.31 150.053 1198.18 160.886C1192.05 171.719 1183.57 180.205 1172.74 186.344C1162.1 192.302 1150.01 195.281 1136.48 195.281ZM1136.48 174.156C1145.5 174.156 1153.35 171.99 1160.02 167.657C1166.88 163.323 1172.11 157.365 1175.72 149.782C1179.51 142.018 1181.4 133.351 1181.4 123.782C1181.4 114.213 1179.6 105.636 1175.99 98.0531C1172.38 90.4699 1167.15 84.6019 1160.29 80.4491C1153.62 76.1158 1145.68 73.9492 1136.48 73.9492C1127.28 73.9492 1119.25 76.0256 1112.39 80.1783C1105.72 84.331 1100.58 90.199 1096.97 97.7823C1093.36 105.366 1091.56 114.032 1091.56 123.782C1091.56 133.532 1093.36 142.289 1096.97 150.053C1100.76 157.636 1105.99 163.594 1112.66 167.927C1119.52 172.08 1127.46 174.156 1136.48 174.156Z",
        "M1038.91 191.217C1028.26 191.217 1020.24 188.508 1014.82 183.092C1009.59 177.675 1006.98 170.002 1006.98 160.071V0.28125H1032.14V158.446C1032.14 162.599 1033.14 165.668 1035.12 167.654C1037.1 169.46 1040.08 170.363 1044.05 170.363H1049.19V191.217H1038.91Z",
        "M912.097 195.279C902.896 195.279 894.868 193.835 888.012 190.946C881.337 187.876 876.105 184.626 872.316 181.196C868.527 177.585 865.821 174.425 864.198 171.717V191.217H839.571V0.28125H865.009V74.218C869.339 68.4402 875.293 63.475 882.87 59.3223C890.447 55.1695 900.1 53.0932 911.826 53.0932C924.997 53.0932 936.633 56.1626 946.736 62.3014C956.839 68.4402 964.597 76.9262 970.009 87.7595C975.602 98.4121 978.398 110.509 978.398 124.051C978.398 137.953 975.602 150.321 970.009 161.155C964.597 171.807 956.839 180.203 946.736 186.342C936.813 192.3 925.267 195.279 912.097 195.279ZM908.038 174.154C916.878 174.154 924.636 172.078 931.311 167.925C938.167 163.773 943.398 157.995 947.007 150.592C950.615 143.009 952.419 134.162 952.419 124.051C952.419 113.94 950.615 105.183 947.007 97.7802C943.398 90.197 938.257 84.4192 931.581 80.4471C924.906 76.2943 917.058 74.218 908.038 74.218C899.198 74.218 891.349 76.2943 884.494 80.4471C877.819 84.5998 872.587 90.4678 868.798 98.051C865.009 105.454 863.115 114.12 863.115 124.051C863.115 134.162 865.009 143.009 868.798 150.592C872.587 158.175 877.819 164.043 884.494 168.196C891.349 172.168 899.198 174.154 908.038 174.154Z",
        "M707.295 0.28125H732.733V115.113L784.962 57.1557H815.542L759.795 117.551L822.308 191.217H790.645L732.733 122.426V191.217H707.295V0.28125Z",
        "M612.284 57.1518H636.91V82.3391C640.519 75.2975 646.021 69.1587 653.418 63.9226C660.815 58.506 670.196 55.7977 681.562 55.7977H685.351V81.2558H678.586C669.024 81.2558 661.176 83.0613 655.042 86.6724C649.088 90.1029 644.668 95.0681 641.781 101.568C639.075 108.068 637.722 115.922 637.722 125.13V191.213H612.284V57.1518Z",
        "M500.626 195.281C487.637 195.281 476.09 192.302 465.987 186.344C456.065 180.205 448.307 171.809 442.714 161.157C437.302 150.323 434.596 137.955 434.596 124.053C434.596 110.511 437.302 98.4142 442.714 87.7615C448.126 76.9283 455.794 68.4423 465.717 62.3035C475.82 56.1647 487.366 53.0953 500.356 53.0953C508.474 53.0953 515.781 54.1786 522.276 56.3452C528.771 58.5119 534.183 61.3105 538.513 64.741C542.843 67.9909 546.271 71.3312 548.797 74.7617V57.1577H573.423V191.219H548.797V171.719C547.173 174.247 544.376 177.316 540.407 180.927C536.438 184.538 531.026 187.879 524.17 190.948C517.495 193.837 509.647 195.281 500.626 195.281ZM504.956 174.156C513.797 174.156 521.554 172.17 528.23 168.198C535.085 164.045 540.407 158.177 544.196 150.594C547.985 143.011 549.879 134.164 549.879 124.053C549.879 114.122 547.985 105.456 544.196 98.0531C540.407 90.4699 535.085 84.6019 528.23 80.4491C521.554 76.2964 513.797 74.22 504.956 74.22C495.936 74.22 488.088 76.2964 481.413 80.4491C474.737 84.4213 469.596 90.199 465.987 97.7823C462.379 105.185 460.575 113.942 460.575 124.053C460.575 134.164 462.379 143.011 465.987 150.594C469.596 157.997 474.737 163.775 481.413 167.927C488.268 172.08 496.116 174.156 504.956 174.156Z",
        "M249.527 0.28125H313.122C331.163 0.28125 347.761 3.98259 362.916 11.3853C378.071 18.6074 390.068 29.4407 398.908 43.885C407.929 58.3293 412.439 75.5721 412.439 95.6136C412.439 115.294 408.109 132.356 399.449 146.801C390.97 161.245 379.243 172.259 364.269 179.842C349.475 187.425 332.787 191.217 314.205 191.217H249.527V0.28125ZM309.604 168.196C324.398 168.196 337.388 165.488 348.573 160.071C359.759 154.655 368.509 146.62 374.823 135.967C381.138 125.134 384.295 111.954 384.295 96.426C384.295 80.1762 381.138 66.6347 374.823 55.8015C368.509 44.7877 359.759 36.6628 348.573 31.4268C337.568 26.0101 324.849 23.3018 310.416 23.3018H276.047V168.196H309.604Z",
    ], box: CGSize(width: 1334.4, height: 196), origin: CGPoint(x: 249.527, y: 0))
    static let thinkingMachines = BrandMark(outlines: [
        "M14 2H48V9H34.5V47H27.5V9H14Z", "M57 2H64V21H85V2H92V47H85V28H64V47H57Z", "M104 2H111V47H104Z", "M124 2H131L151 34V2H158V47H151L131 15V47H124Z",
        "M171 2H178V21H185L197 2H205.5L191.5 24.5L206 47H197.5L185 28H178V47H171Z", "M215 2H222V47H215Z", "M234 2H241L262 34V2H269V47H262L241 15V47H234Z",
        "M288 2H309L316 9V15H309V11.5L306.5 9H290.5L288 11.5V37.5L290.5 40H306.5L309 37.5V29H299V22.5H316V40L309 47H288L281 40V9Z",
        "M2 79H10L23 108L36 79H44V124H36.5V95.5L26 118H20L9.5 95.5V124H2Z", "M67.5 79H75.5L91 124H83.5L80 113.5H63L59.5 124H52ZM65.2 106.8H77.8L71.5 87.5Z",
        "M104.5 79H126L133 86V92H125.5V88.5L123 86H107.5L105 88.5V114.5L107.5 117H123L125.5 114.5V111H133V117L126 124H104.5L97.5 117V86Z",
        "M143 79H150V98H171V79H178V124H171V105H150V124H143Z", "M190 79H197V124H190Z", "M210 79H217L237 111V79H244V124H237L217 92V124H210Z",
        "M257 79H288V86H264V98H286V104.5H264V117H288V124H257Z",
        "M303.5 79H323.5L330 85.5V91H322.5V88L320.5 86H306.5L304.5 88V95.5L306.5 97.5H323.5L330 104V117.5L323.5 124H303.5L297 117.5V111H304.5V115L306.5 117H320.5L322.5 115V106.5L320.5 104.5H303.5L297 98V85.5Z",
    ], box: CGSize(width: 332, height: 126))
    static let qwen = BrandMark(outlines: [
        "M19.713 2.825H13.806C13.806 2.574 13.74 2.322 13.61 2.097L12.819 0.728C12.558 0.278 12.079 0.001 11.559 0H9.979C9.459 0 8.979 0.275 8.719 0.728L6.299 4.918C6.039 5.367 6.039 5.922 6.299 6.371L7.09 7.741C7.35 8.189 7.83 8.468 8.35 8.468H19.71C20.23 8.468 20.71 8.193 20.97 7.74L21.76 6.37C22.019 5.921 22.019 5.368 21.76 4.919L20.97 3.549C20.709 3.099 20.23 2.822 19.71 2.821Z",
        "M0.195 9.905L3.146 15.02C2.926 15.148 2.743 15.331 2.615 15.551L1.824 16.921C1.564 17.37 1.564 17.924 1.824 18.373L2.614 19.743C2.874 20.191 3.354 20.47 3.874 20.47H8.714C9.234 20.47 9.714 20.195 9.974 19.742L10.764 18.372C11.023 17.923 11.023 17.37 10.764 16.921L5.086 7.083C4.825 6.633 4.346 6.356 3.826 6.355H2.246C1.726 6.355 1.246 6.631 0.986 7.083L0.196 8.453C-0.064 8.902 -0.064 9.456 0.196 9.905Z",
        "M16.084 23.272L19.035 18.157C19.252 18.282 19.504 18.353 19.763 18.353H21.345C21.865 18.353 22.345 18.078 22.605 17.625L23.395 16.255C23.654 15.806 23.654 15.253 23.395 14.804L20.975 10.613C20.715 10.164 20.235 9.887 19.716 9.885H18.134C17.614 9.885 17.134 10.161 16.875 10.613L11.197 20.451C10.937 20.9 10.937 21.454 11.197 21.903L11.987 23.273C12.247 23.721 12.727 24 13.247 24H14.829C15.349 24 15.829 23.725 16.089 23.272Z",
    ], box: CGSize(width: 24, height: 24))
    static let near = BrandMark(outlines: ["M70.6 5.2L53.4 33.1C52.1 35 54.6 37.3 56.4 35.7L74.9 17.6C75.4 17.2 76.1 17.5 76.1 18.2V70.4C76.1 71.1 75.2 71.4 74.8 70.9L21.9 5.5C19.6 2.7 16.3 1 12.7 1H11C4.9 1 0 5.9 0 12V78C0 84.1 4.9 89 11 89C14.8 89 18.4 87 20.4 83.8L36.6 56.9C37.9 55 35.4 52.7 33.6 54.3L15.1 72.4C14.6 72.8 13.9 72.5 13.9 71.8V19.6C13.9 18.9 14.8 18.6 15.2 19.1L68.1 84.5C70.4 87.3 73.7 89 77.3 89H79C85.1 89 90 84.1 90 78V12C90 5.9 85.1 1 79 1C75.2 1 71.6 3 69.6 5.2Z"], box: CGSize(width: 90, height: 90))
    static let phala = BrandMark(outlines: ["M11.2 29.3337H16.5333V37.3337H11.2V29.3337Z", "M32.5333 16.0003H37.8667V24.0003H32.5333V16.0003Z", "M16.5333 24.0003H32.5333V29.3337H16.5333V24.0003Z", "M11.2 10.667H32.5333V16.0003H16.5333V24.0003L11.2 23.9337V10.667Z"], box: CGSize(width: 26.6667, height: 26.6667), origin: CGPoint(x: 11.2, y: 10.667))
    static let base = BrandMark(outlines: ["M54.921 110.034C85.359 110.034 110.034 85.402 110.034 55.017C110.034 24.6319 85.359 0 54.921 0C26.0432 0 2.35281 22.1714 0 50.3923H72.8467V59.6416H0C2.35281 87.8625 26.0432 110.034 54.921 110.034Z"], box: CGSize(width: 111, height: 111))
    static let ethereumTop = BrandMark(outlines: ["M12 2.2L5.8 12.3L12 16L18.2 12.3L12 2.2Z"], box: CGSize(width: 24, height: 24))
    static let ethereumBottom = BrandMark(outlines: ["M12 17.5L5.8 13.8L12 21.8L18.2 13.8L12 17.5Z"], box: CGSize(width: 24, height: 24))
    static let chutes = BrandMark(outlines: [
        "M38.01 39.6943C37.1263 41.1364 35.2525 41.4057 34.0442 40.2642L28.6738 35.1904C27.4656 34.049 27.4843 32.0273 28.7133 30.9115L34.1258 25.9979C40.1431 20.5352 48.069 18.406 55.6129 20.2255L59.6853 21.2078C59.8306 21.2428 59.9654 21.3165 60.0771 21.422C60.6663 21.9787 60.3364 23.0194 59.552 23.078L59.465 23.0845C52.0153 23.6409 45.1812 27.9913 40.9759 34.8542L38.01 39.6943Z",
        "M15.296 36.5912C14.1726 37.8368 12.2763 37.7221 11.2913 36.349L0.547139 21.3709C-0.432786 20.0048 -0.0547272 18.0273 1.34794 17.1822L22.7709 4.27482C29.6029 0.158495 37.7319 -0.277291 44.8086 3.0934L60.3492 10.4956C60.5897 10.6101 60.7997 10.7872 60.9599 11.0106C61.8149 12.2025 60.8991 13.9056 59.5058 13.7148L50.2478 12.4467C42.8554 11.4342 35.4143 14.2848 30.1165 20.1587L15.296 36.5912Z",
    ], box: CGSize(width: 62, height: 41))
    static let prime = BrandMark(outlines: [
        "M22.83 9.55C22.8 9.55 22.75 9.56 22.69 9.56L22.69 9.55C22.53 9.59 22.33 9.57 22.12 9.56C21.51 9.52 20.87 9.48 21.08 10.72C21.13 11 20.8 11.07 20.58 11.08C19.95 11.11 19.32 11.13 18.69 11.11C18.57 11.11 18.45 11.01 18.34 10.92L18.29 10.87C18.27 10.86 18.34 10.65 18.38 10.65C18.99 10.61 19.21 10.2 19.43 9.78C19.55 9.58 19.66 9.37 19.82 9.21C21.27 7.77 22.76 6.35 24.46 5.19C24.62 5.08 24.82 4.97 24.96 5.17C25.07 5.32 24.97 5.41 24.87 5.5L24.75 5.62C24.65 5.78 24.46 5.9 24.28 6.02C23.93 6.26 23.58 6.49 23.84 7.04C24.06 7.51 23.86 7.6 23.55 7.73L23.13 7.89C22.84 8 22.55 8.1 22.29 8.26C22.03 8.42 21.91 8.73 22.33 8.91C23.26 9.3 25.68 8.67 26.15 7.8C26.59 6.98 27.24 6.37 27.9 5.77L28.97 4.71C29.68 3.9 30.51 3.19 31.35 2.49L32.58 1.42C32.88 1.15 33 0.79 32.77 0.39C32.53 0 32.13 -0.05 31.76 0.04C29.3 0.62 26.92 1.4 24.8 2.86C21.43 5.19 18.05 7.51 14.64 9.8C13.48 10.57 12.77 10.19 12.39 8.85C11.52 5.85 10.26 3.24 6.64 2.84C5.31 2.69 4.34 3.52 4.53 4.83C4.63 5.5 4.54 6.13 4.22 6.76L4 7.17C3.51 8.13 3.01 9.1 2.7 10.11L2.62 10.38C2.34 11.22 1.99 12.28 3.66 12.33C3.73 12.34 3.86 12.51 3.85 12.57C3.81 12.73 3.74 12.91 3.62 12.99C2.01 14.18 0.69 15.61 0.13 17.55C-0.16 18.53 0.03 19.54 0.86 20.3C1.46 20.84 2.23 21.16 2.9 20.7C3.51 20.29 4.18 20.01 4.85 19.73C5.44 19.48 6.02 19.24 6.57 18.9L7.02 18.67C7.47 18.46 7.93 18.25 7.85 17.86C7.72 17.25 7.08 16.68 6.54 16.24C6.01 15.8 4.66 12.84 4.82 12.13C5.04 11.14 5.55 10.28 6.06 9.42C6.49 8.68 6.93 7.95 7.19 7.13C7.3 6.79 7.71 6.6 8.1 6.74C8.37 6.83 8.33 7.08 8.29 7.31L7.81 9.98L7.57 11.31C7.52 11.59 7.61 11.82 7.9 11.88C8.47 11.99 8.45 12.24 8.2 12.68C7.93 13.15 7.89 13.71 8.19 14.14C8.5 14.57 9.01 14.66 9.52 14.4C9.84 14.24 10.1 14.39 10.09 14.71C10.07 16.45 10.8 16.06 11.68 15.3L12.04 15.13L12.29 15.04C13.95 14.45 15.61 13.86 16.55 12.16C16.63 12.03 16.86 11.96 17.08 11.9C18.16 11.61 19.25 11.61 20.35 11.6C21.17 11.6 21.99 11.6 22.81 11.47C23.61 11.35 24.48 10.88 24.49 10.11C24.49 9.48 24.02 9.52 23.54 9.56C23.33 9.58 23.13 9.59 22.96 9.56L22.83 9.55Z",
        "M10.21 18.29C10.01 19.62 10.51 20.75 12.58 20.73C14.35 20.66 16.35 19.59 18.3 18.22C19.59 17.32 20.7 16.37 21.43 14.96C21.96 13.93 21.68 13.1 20.88 12.37C20.53 12.05 20.19 12.02 19.8 12.4C18.39 13.78 16.64 14.53 14.85 15.28C14.39 15.47 13.87 15.57 13.35 15.67C11.95 15.92 10.52 16.19 10.21 18.29Z",
    ], box: CGSize(width: 33, height: 21))
    static let openRouter = BrandMark(outlines: [
        "M303.95 17.2C346.74 17.2 381.44 51.89 381.44 94.69C381.44 137.48 346.74 172.18 303.95 172.18L380.81 249.04C390.57 258.8 383.66 275.5 369.85 275.5H148.97C77.64 275.5 19.82 217.68 19.82 146.35C19.82 75.02 77.64 17.2 148.97 17.2H303.95ZM148.97 68.86C106.17 68.86 71.48 103.55 71.48 146.35C71.48 189.14 106.17 223.84 148.97 223.84C191.76 223.84 226.46 189.14 226.46 146.35C226.46 103.55 191.76 68.86 148.97 68.86Z",
    ], box: CGSize(width: 366, height: 259), origin: CGPoint(x: 19.82, y: 17.2))
    static let akashML = BrandMark(outlines: [
        "M8.26 13C8.43 13 8.57 12.86 8.57 12.69V5.45C8.57 5.08 8.51 4.74 8.38 4.44C8.25 4.14 8.07 3.88 7.84 3.67C7.62 3.45 7.35 3.29 7.04 3.17C6.73 3.06 6.39 3 6.03 3C5.54 3 5.09 3.14 4.68 3.41C4.28 3.68 3.99 4.06 3.82 4.55L1.02 12.47C0.93 12.73 1.12 13 1.39 13H2.51C2.68 13 2.83 12.89 2.88 12.73L5.39 5.39C5.46 5.19 5.54 5.03 5.62 4.92C5.71 4.81 5.83 4.75 5.99 4.75C6.48 4.75 6.73 5.04 6.73 5.62V12.69C6.73 12.86 6.87 13 7.04 13H8.26Z",
        "M13.19 7.54C13.26 7.33 13.58 7.35 13.62 7.58L13.62 7.61C13.76 8.42 14.4 9.06 15.21 9.2L15.28 9.21C15.47 9.28 15.47 9.56 15.28 9.63L15.21 9.65C14.45 9.78 13.84 10.35 13.65 11.09L13.62 11.27C13.58 11.5 13.27 11.51 13.19 11.31L13.17 11.24C13.15 11.1 13.11 10.91 12.99 10.71C12.87 10.52 12.67 10.32 12.31 10.17C11.9 10 11.26 9.88 10.42 9.8C9.58 9.73 8.53 9.69 7.33 9.69H5C4.83 9.69 4.7 9.57 4.7 9.43C4.71 9.3 4.82 9.18 5.03 9.18H7.33C8.68 9.18 9.78 9.13 10.64 9.04C11.5 8.94 12.12 8.79 12.49 8.59C13.01 8.31 13.13 7.85 13.17 7.61L13.19 7.54Z",
    ], box: CGSize(width: 16, height: 16))
    static let surplusMark = BrandMark(outlines: [
        "M9.2 2H20.8C21.5 2 21.8 2.8 21.3 3.3L14.2 10.2H18.4C20.5 10.2 22 11.8 22 13.9C22 15 21.5 16.1 20.7 16.9L15.4 22H3.2C2.5 22 2.2 21.2 2.7 20.7L9.8 13.8H5.6C3.5 13.8 2 12.2 2 10.1C2 9 2.5 7.9 3.3 7.1L9.2 2ZM10.7 8.4V10.7H8.4V13.3H10.7V15.6H13.3V13.3H15.6V10.7H13.3V8.4H10.7Z",
    ], box: CGSize(width: 24, height: 24))

    func path(in rect: CGRect) -> Path {
        var path = Path()
        for outline in outlines {
            let s = Scanner(string: outline); var cmd: Character = "M"
            func pt() -> CGPoint { CGPoint(x: s.scanDouble() ?? 0, y: s.scanDouble() ?? 0) }
            while !s.isAtEnd {
                if let ls = s.scanCharacters(from: .letters) { for c in ls { cmd = c; if c == "Z" { path.closeSubpath() } }; continue }
                switch cmd {
                case "M": path.move(to: pt()); cmd = "L"
                case "H": path.addLine(to: CGPoint(x: s.scanDouble() ?? 0, y: path.currentPoint?.y ?? 0))
                case "V": path.addLine(to: CGPoint(x: path.currentPoint?.x ?? 0, y: s.scanDouble() ?? 0))
                case "C": let a = pt(), b = pt(); path.addCurve(to: pt(), control1: a, control2: b)
                default: path.addLine(to: pt())
                }
            }
        }
        let scale = min(rect.width / box.width, rect.height / box.height)
        return path.applying(CGAffineTransform(translationX: rect.midX - box.width * scale / 2, y: rect.midY - box.height * scale / 2).scaledBy(x: scale, y: scale).translatedBy(x: -origin.x, y: -origin.y))
    }
}

private let eigenBlue = Color(red: 0x14 / 255.0, green: 0x56 / 255.0, blue: 0xFF / 255.0)

struct BoundlessTempoMarks: View { var body: some View { HStack(spacing: 6) { BrandMark.boundless.fill(style: FillStyle(eoFill: true)).frame(width: 16, height: 16); BrandMark.tempo.fill().frame(width: 13, height: 13) }.accessibilityHidden(true) } }
struct BoundlessTempoButton: View { var arrowEdge: Edge = .bottom; var body: some View { InfoButton("Boundless and Tempo", hint: BoundlessTempoNote.words, arrowEdge: arrowEdge) { BoundlessTempoMarks() } note: { BoundlessTempoNote() } } }
struct BoundlessTempoNote: View {
    static let words = "Boundless runs the model. Cloak pays it for each request in USDC.e on Tempo, from the wallet on this Mac. There's no account at Boundless and no key to keep."
    static let post = URL(string: "https://boundless.network/news/mpp-payments")!
    var body: some View { VStack(alignment: .leading, spacing: 8) { Text(Self.words).textSelection(.enabled).fixedSize(horizontal: false, vertical: true); HStack(spacing: 12) { Link("Boundless post", destination: Self.post); Link("Tempo", destination: URL(string: "https://tempo.xyz")!); Link("MPP", destination: URL(string: "https://mpp.dev")!); Link("GitHub", destination: URL(string: "https://github.com/tempoxyz/mpp-rs")!) } }.font(.callout).padding(14).frame(width: 310, alignment: .leading) }
}
struct EthereumMark: View { var size: CGFloat = 18; var body: some View { ZStack { BrandMark.ethereumTop.fill(.primary); BrandMark.ethereumBottom.fill(.primary.opacity(0.65)) }.frame(width: size, height: size).accessibilityHidden(true) } }
struct ZkApiCircleMark: View {
    var size: CGFloat = 18
    var body: some View {
        ZStack {
            Circle().stroke(.primary, lineWidth: max(1.25, size * 0.085)).frame(width: size * 0.94, height: size * 0.94)
            EthereumMark(size: size * 0.62)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
struct EngyMark: View {
    var size: CGFloat = 18
    var body: some View {
        let orange = Color(red: 0xF5 / 255.0, green: 0x51 / 255.0, blue: 0x1E / 255.0)
        Canvas { ctx, sz in
            let s = min(sz.width, sz.height) / 1024.0
            let ox = (sz.width - 1024 * s) / 2, oy = (sz.height - 1024 * s) / 2
            for r in [CGRect(x: 205, y: 246, width: 472, height: 132), CGRect(x: 347, y: 444, width: 472, height: 134), CGRect(x: 205, y: 647, width: 472, height: 132)] {
                let rect = CGRect(x: ox + r.minX * s, y: oy + r.minY * s, width: r.width * s, height: r.height * s)
                ctx.fill(Path(roundedRect: rect, cornerRadius: rect.height / 2), with: .color(orange))
            }
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}
struct DeepInfraMark: View {
    var size: CGFloat = 18
    var body: some View {
        let blue = Color(red: 0x6F / 255.0, green: 0x7E / 255.0, blue: 0xFF / 255.0)
        Canvas { ctx, sz in
            let s = min(sz.width, sz.height) / 24.0
            let ox = (sz.width - 24 * s) / 2, oy = (sz.height - 24 * s) / 2
            let nodes: [(CGFloat, CGFloat)] = [
                (4.2, 6.2), (4.2, 12), (4.2, 17.8),
                (12, 3.2), (12, 9.1), (12, 14.9), (12, 20.8),
                (19.8, 6.2), (19.8, 12), (19.8, 17.8),
            ]
            let edges: [(CGPoint, CGPoint)] = [
                (.init(x: 6.8, y: 5.1), .init(x: 9.4, y: 4.1)), (.init(x: 6.8, y: 7.3), .init(x: 9.4, y: 8.2)),
                (.init(x: 6.8, y: 11.0), .init(x: 9.4, y: 10.0)), (.init(x: 6.8, y: 13.0), .init(x: 9.4, y: 14.0)),
                (.init(x: 6.8, y: 16.8), .init(x: 9.4, y: 15.8)), (.init(x: 6.8, y: 18.8), .init(x: 9.4, y: 19.8)),
                (.init(x: 14.6, y: 4.1), .init(x: 17.2, y: 5.1)), (.init(x: 14.6, y: 8.2), .init(x: 17.2, y: 7.3)),
                (.init(x: 14.6, y: 10.0), .init(x: 17.2, y: 11.0)), (.init(x: 14.6, y: 14.0), .init(x: 17.2, y: 13.0)),
                (.init(x: 14.6, y: 15.8), .init(x: 17.2, y: 16.8)), (.init(x: 14.6, y: 19.8), .init(x: 17.2, y: 18.8)),
            ]
            for (a, b) in edges {
                var p = Path(); p.move(to: CGPoint(x: ox + a.x * s, y: oy + a.y * s)); p.addLine(to: CGPoint(x: ox + b.x * s, y: oy + b.y * s))
                ctx.stroke(p, with: .color(blue.opacity(0.85)), style: StrokeStyle(lineWidth: max(1.2, 1.8 * s), lineCap: .round))
            }
            for (nx, ny) in nodes {
                let r = 2.05 * s
                ctx.fill(Path(ellipseIn: CGRect(x: ox + nx * s - r, y: oy + ny * s - r, width: r * 2, height: r * 2)), with: .color(blue))
            }
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}
struct CloudProviderLogo: View {
    let provider: SettingsView.CloudProviderTab; var size: CGFloat = 18
    static func forChat(kind: Chat.Kind, providerName: String?) -> SettingsView.CloudProviderTab? {
        switch kind {
        case .llama: nil
        case .near: .near
        case .v: .zkapi
        case .token:
            switch providerName?.lowercased() {
            case "venice": .venice
            case "surplus": .surplus
            case "orbio", "orbio incognito", "orbio gateway": .orbio
            case "opengradient", "opengradient private", "opengradient verified": .openGradient
            case "prime", "prime intellect": .primeInference
            case "openrouter": .openRouter
            case "engy": .engy
            case "deepinfra": .deepInfra
            case "akashml": .akashMl
            case "phala": .phala
            case "chutes": .chutes
            default: .boundless
            }
        }
    }
    var body: some View {
        Group {
            switch provider {
            case .zkapi: ZkApiCircleMark(size: size)
            case .near: BrandMark.near.fill(.primary).frame(width: size * 0.9, height: size * 0.9)
            case .phala: BrandMark.phala.fill(.primary).frame(width: size * 0.9, height: size * 0.9)
            case .boundless: BrandMark.boundless.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size, height: size)
            case .venice: BrandMark.venice.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size * 0.92, height: size)
            case .surplus: BrandMark.surplusMark.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size * 0.95, height: size * 0.95)
            case .chutes: BrandMark.chutes.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size * 1.15, height: size * 0.78)
            case .orbio:
                ZStack {
                    Circle().stroke(.primary, lineWidth: max(1.4, size * 0.11)).frame(width: size * 0.88, height: size * 0.88)
                    Circle().fill(.primary).frame(width: size * 0.34, height: size * 0.34)
                }
            case .openGradient: Image(systemName: "checkmark.shield.fill").font(.system(size: size * 0.85, weight: .semibold)).foregroundStyle(.primary)
            case .primeInference: BrandMark.prime.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size * 1.15, height: size * 0.76)
            case .openRouter: BrandMark.openRouter.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size * 1.1, height: size * 0.8)
            case .engy: EngyMark(size: size)
            case .deepInfra: DeepInfraMark(size: size)
            case .akashMl: BrandMark.akashML.fill(.primary, style: FillStyle(eoFill: true)).frame(width: size, height: size)
            case .wallets: Image(systemName: "square.grid.2x2").font(.system(size: size * 0.82, weight: .semibold))
            }
        }
        .frame(width: size + 4, height: size + 4)
        .accessibilityHidden(true)
    }
}
private struct ExternalPillLink<Leading: View>: View {
    let title: String; let url: URL; let tip: String; @ViewBuilder var leading: () -> Leading
    var body: some View {
        Link(destination: url) {
            HStack(spacing: 4) { leading(); Text(title).font(.caption).foregroundStyle(.secondary).lineLimit(1); Image(systemName: "arrow.up.right").font(.caption2).foregroundStyle(.tertiary).accessibilityHidden(true) }
                .fixedSize().padding(.horizontal, 8).padding(.vertical, 4).background(.quaternary.opacity(0.6), in: Capsule()).contentShape(.capsule)
        }.buttonStyle(.plain).hover(Capsule()).tip(tip)
    }
}
struct DarkbloomBrandHeader: View {
    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    BrandMark.darkbloomMark.fill(eigenBlue).frame(width: 21, height: 24).accessibilityHidden(true)
                    BrandMark.darkbloomWordmark.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 136, height: 20).accessibilityLabel("Darkbloom")
                    Spacer()
                    HStack(spacing: 6) {
                        ExternalPillLink(title: "Eigen Labs", url: URL(string: "https://darkbloom.dev")!, tip: "Open darkbloom.dev") { BrandMark.darkbloomMark.fill(.secondary).frame(width: 10, height: 12).accessibilityHidden(true) }
                        ExternalPillLink(title: "GitHub", url: URL(string: "https://github.com/Layr-Labs/d-inference")!, tip: "Open Layr-Labs/d-inference on GitHub") { EmptyView() }
                    }
                }
                Text("Serve inference from your machine and earn.").font(.headline).fixedSize(horizontal: false, vertical: true)
                Text("Choose which model to serve and set how much compute and unified RAM Darkbloom can max out at while your Mac is in use versus when it's idle.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
        }
    }
}

struct IntegrationCardSpec: Identifiable {
    enum MarkKind { case thinkingMachinesWordmark, qwen, newmean, boundless, tempo, near, phala, surplus, venice, base, ethereum, darkbloom }
    struct Partner: Identifiable {
        let id, name: String; let mark: MarkKind; let url: URL; var hidesTextLabel = false
        init(_ id: String, name: String, mark: MarkKind, url: String, hidesTextLabel: Bool = false) { self.id = id; self.name = name; self.mark = mark; self.url = URL(string: url)!; self.hidesTextLabel = hidesTextLabel }
    }
    struct PillLink: Identifiable {
        let title: String; let url: URL; var id: String { title + url.absoluteString }
        init(_ title: String, _ url: String) { self.title = title; self.url = URL(string: url)! }
    }
    let id, eyebrow, note, summary: String; let partners: [Partner]; let noteURL: URL?; let pills: [PillLink]

    static let thinkingMachines = IntegrationCardSpec(id: "thinking-machines", eyebrow: "LOCAL AI", note: "Inkling 2 Mini · 2 Small", summary: "Open-weight reasoning models running offline on Apple silicon via MLX and nanoattention.", partners: [.init("thinking-machines", name: "Thinking Machines", mark: .thinkingMachinesWordmark, url: "https://thinkingmachines.ai", hidesTextLabel: true)], noteURL: URL(string: "https://huggingface.co/thinkingmachines/Inkling-2-Mini"), pills: [.init("thinkingmachines.ai", "https://thinkingmachines.ai")])
    static let qwen = IntegrationCardSpec(id: "qwen", eyebrow: "LOCAL AI", note: "Qwen 3.8 Flash Next · 3.8 · 3.5", summary: "Recommended local coding, vision, and on-device prompt rewriting models from the Qwen team.", partners: [.init("qwen", name: "Qwen", mark: .qwen, url: "https://qwen.ai")], noteURL: URL(string: "https://huggingface.co/Qwen"), pills: [.init("qwen.ai", "https://qwen.ai")])
    static let newmean = IntegrationCardSpec(id: "newmean", eyebrow: "LOCAL AI", note: "Newmean PII · On-device NER", summary: "Optional 12.1 MB model that finds personal details on your Mac for Cloak’s Firewall.", partners: [.init("newmean", name: "Newmean AI", mark: .newmean, url: "https://huggingface.co/newmean-ai/pii-medium")], noteURL: URL(string: "https://huggingface.co/newmean-ai/pii-medium"), pills: [.init("Hugging Face", "https://huggingface.co/newmean-ai/pii-medium")])
    static let localCards = [thinkingMachines, qwen, newmean]
    static let boundless = IntegrationCardSpec(id: "boundless-tempo", eyebrow: "PRIVATE CLOUD", note: "Tempo USDC.e · MPP", summary: "Pay-per-prompt open-weight inference over HTTP 402 MPP sessions using Tempo USDC.e.", partners: [.init("boundless", name: "Boundless", mark: .boundless, url: "https://boundless.network"), .init("tempo", name: "Tempo", mark: .tempo, url: "https://tempo.xyz")], noteURL: URL(string: "https://mpp.dev"), pills: [.init("Boundless", "https://boundless.network"), .init("Tempo", "https://tempo.xyz")])
    static let near = IntegrationCardSpec(id: "near", eyebrow: "PRIVATE CLOUD", note: "Hardware TEE", summary: "Hardware-attested Intel TDX + NVIDIA GPU enclaves with end-to-end encryption and optional Trace Commons export.", partners: [.init("near", name: "NEAR AI", mark: .near, url: "https://cloud.near.ai")], noteURL: URL(string: "https://cloud.near.ai"), pills: [.init("NEAR AI Cloud", "https://cloud.near.ai"), .init("Gateway", "https://gateway.near.ai")])
    static let phala = IntegrationCardSpec(id: "phala", eyebrow: "PRIVATE CLOUD", note: "Hardware TEE", summary: "Open models behind Phala's hardware-checked gateway. Cloak checks the gateway's public code before it sends and keeps Phala's receipt for each reply.", partners: [.init("phala", name: "Phala", mark: .phala, url: "https://phala.com")], noteURL: URL(string: "https://phala.com"), pills: [.init("Phala Cloud", "https://cloud.phala.com")])
    static let surplus = IntegrationCardSpec(id: "surplus-base", eyebrow: "PRIVATE CLOUD", note: "Order-book · Base USDC x402", summary: "Order-book inference across 500+ models with Surplus model-integrity checks, paid per prompt via gasless Base USDC (x402) or your own Surplus API key. Cloak strips secrets/PII locally and hides your IP over Tor.", partners: [.init("surplus", name: "Surplus", mark: .surplus, url: "https://surplusintelligence.ai"), .init("base", name: "Base", mark: .base, url: "https://base.org")], noteURL: URL(string: "https://surplusintelligence.ai/docs/marketplace/provider-verification"), pills: [.init("Surplus Intelligence", "https://surplusintelligence.ai"), .init("Verification Docs", "https://surplusintelligence.ai/docs/marketplace/provider-verification"), .init("Base", "https://base.org")])
    static let venice = IntegrationCardSpec(id: "venice-base", eyebrow: "PRIVATE CLOUD", note: "DIEM / Credits · Base USDC", summary: "Zero-data-retention cloud inference using your Venice account (daily DIEM credits / account credits) or a local Base USDC wallet (x402).", partners: [.init("venice", name: "Venice", mark: .venice, url: "https://venice.ai"), .init("base", name: "Base", mark: .base, url: "https://base.org")], noteURL: URL(string: "https://venice.ai"), pills: [.init("Venice", "https://venice.ai"), .init("Base", "https://base.org")])
    static let zkapi = IntegrationCardSpec(id: "ethereum-zkapi", eyebrow: "PRIVATE CLOUD", note: "zkAPI · ETH", summary: "Unlinkable zero-knowledge ETH credentials minted freshly per prompt over Tor with Cover Traffic and local prompt rewriting.", partners: [.init("ethereum", name: "Ethereum", mark: .ethereum, url: "https://ethereum.org")], noteURL: URL(string: "https://zkapi.openanonymity.ai"), pills: [.init("zkAPI", "https://zkapi.openanonymity.ai"), .init("Ethereum", "https://ethereum.org")])
    static let privateCloudCards = [boundless, near, surplus, venice, zkapi]
    static let darkbloom = IntegrationCardSpec(id: "darkbloom", eyebrow: "DARKBLOOM EARN", note: "EigenLayer · Apple Silicon", summary: "Decentralized Apple silicon inference serving runtime and network by Eigen Labs.", partners: [.init("darkbloom", name: "Darkbloom", mark: .darkbloom, url: "https://darkbloom.dev")], noteURL: URL(string: "https://eigenlayer.xyz"), pills: [.init("darkbloom.dev", "https://darkbloom.dev"), .init("eigenlayer.xyz", "https://eigenlayer.xyz")])
    static let inferenceServingCards = [darkbloom]
}

struct PartnerMarkGlyph: View {
    let kind: IntegrationCardSpec.MarkKind; var scale: CGFloat = 1.0
    var body: some View {
        Group {
            switch kind {
            case .thinkingMachinesWordmark: BrandMark.thinkingMachines.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 72 * scale, height: 28 * scale)
            case .qwen: BrandMark.qwen.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 17 * scale, height: 17 * scale)
            case .newmean: Image(systemName: "shield.lefthalf.filled").font(.system(size: 15 * scale, weight: .semibold))
            case .boundless: BrandMark.boundless.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 18 * scale, height: 18 * scale)
            case .tempo: BrandMark.tempo.fill(.primary).frame(width: 14 * scale, height: 14 * scale)
            case .near: BrandMark.near.fill(.primary).frame(width: 16 * scale, height: 16 * scale)
            case .phala: BrandMark.phala.fill(.primary).frame(width: 16 * scale, height: 16 * scale)
            case .surplus: BrandMark.surplusMark.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 17 * scale, height: 17 * scale)
            case .venice: BrandMark.venice.fill(.primary, style: FillStyle(eoFill: true)).frame(width: 17 * scale, height: 19 * scale)
            case .base: BrandMark.base.fill(.primary).frame(width: 16 * scale, height: 16 * scale)
            case .ethereum: EthereumMark(size: 18 * scale)
            case .darkbloom: BrandMark.darkbloomMark.fill(eigenBlue).frame(width: 15 * scale, height: 18 * scale)
            }
        }.foregroundStyle(.primary).accessibilityHidden(true)
    }
}

private struct PartnerLockupLink: View {
    let partner: IntegrationCardSpec.Partner; var markScale: CGFloat = 1.0; var font: Font = .title3.weight(.semibold); var allowShrink = false
    var body: some View {
        Link(destination: partner.url) {
            HStack(spacing: 6) {
                PartnerMarkGlyph(kind: partner.mark, scale: markScale)
                if !partner.hidesTextLabel {
                    if allowShrink {
                        Text(partner.name).font(font).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.75)
                    } else {
                        Text(partner.name).font(font).foregroundStyle(.primary).lineLimit(1).fixedSize()
                    }
                }
            }.padding(.horizontal, 6).padding(.vertical, 3).contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }.buttonStyle(.plain).hover(RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityLabel(partner.name).tip("Open \(partner.url.host() ?? partner.name)")
    }
}

struct PrivateCloudBrandHeader: View {
    let spec: IntegrationCardSpec; let showFunds: () -> Void
    private var pillBar: some View {
        HStack(spacing: 6) {
            ForEach(spec.pills) { pill in ExternalPillLink(title: pill.title, url: pill.url, tip: "Open \(pill.url.host() ?? pill.title)") { EmptyView() } }
            Button("Overview…", action: showFunds).controlSize(.small).fixedSize()
                .tip("Open Cloud AI Overview to inspect balances and providers.")
        }
    }
    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Text("\(spec.eyebrow) · \(spec.note)").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                        Spacer(minLength: 8)
                        pillBar.fixedSize(horizontal: true, vertical: false)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("\(spec.eyebrow) · \(spec.note)").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).lineLimit(2)
                        pillBar
                    }
                }
                HStack(spacing: 6) {
                    ForEach(Array(spec.partners.enumerated()), id: \.element.id) { idx, p in
                        if idx > 0 { Text("+").font(.callout.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) }
                        PartnerLockupLink(partner: p, markScale: 1.15)
                    }
                }.padding(.leading, -6)
                Text(spec.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
        }
    }
}

struct IntegrationCardView: View {
    let spec: IntegrationCardSpec; @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
    var body: some View {
        VStack(spacing: 8) {
            Text(spec.eyebrow).font(.caption2.weight(.semibold)).tracking(1.1).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 2)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) { ForEach(Array(spec.partners.enumerated()), id: \.element.id) { i, p in if i > 0 { Text("+").font(.caption.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) }; PartnerLockupLink(partner: p) } }
                VStack(spacing: 2) { ForEach(Array(spec.partners.enumerated()), id: \.element.id) { i, p in HStack(spacing: 4) { PartnerLockupLink(partner: p, markScale: 0.95, font: .body.weight(.semibold), allowShrink: true); if i == 0 && spec.partners.count > 1 { Text("+").font(.caption2.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) } } } }
            }
            Spacer(minLength: 2)
            if let url = spec.noteURL { Link(destination: url) { Text(spec.note).font(.caption).foregroundStyle(.secondary).lineLimit(2).multilineTextAlignment(.center).truncationMode(.tail) }.buttonStyle(.plain).tip("\(spec.note) — Open \(url.host() ?? spec.note)") }
            else { Text(spec.note).font(.caption).foregroundStyle(.secondary).lineLimit(2).multilineTextAlignment(.center).truncationMode(.tail).help(spec.note) }
        }
        .frame(maxWidth: .infinity, minHeight: 96).padding(12)
        .background(Color.primary.opacity(hovering ? 0.055 : 0.03), in: shape).overlay(shape.stroke(Color.primary.opacity(hovering ? 0.22 : 0.11), lineWidth: 1))
        .onHover { hovering = $0 }.animation(reduceMotion ? nil : Motion.quick, value: hovering)
    }
}
