// Original 20-point paths. Ordering follows surface::Icon.
static CGPathRef symbolPath(uint32_t icon, CGFloat scale) {
    CGMutablePathRef p = CGPathCreateMutable();
    CGAffineTransform t = CGAffineTransformMakeScale(scale, scale);
#define M(x, y) CGPathMoveToPoint(p, &t, (x), (y))
#define L(x, y) CGPathAddLineToPoint(p, &t, (x), (y))
#define C(a, b, c, d, x, y) CGPathAddCurveToPoint(p, &t, (a), (b), (c), (d), (x), (y))
#define O(x, y, r) CGPathAddEllipseInRect(p, &t, CGRectMake((x) - (r), (y) - (r), 2 * (r), 2 * (r)))
    switch (icon) {
    case 0:
        M(6.7, 9.7);
        L(12, 4.4);
        C(15.8, .6, 21.1, 6, 17.1, 10);
        L(14.3, 12.8);
        break;
    case 1:
        M(13.3, 10.3);
        L(8, 15.6);
        C(4.2, 19.4, -1.1, 14, 2.9, 10);
        L(5.7, 7.2);
        break;
    case 2:
        O(8.4, 8.4, 5.9);
        M(13, 13);
        L(17.4, 17.4);
        break;
    case 3:
        M(17, 8);
        C(15, 1, 5, 1, 3, 8);
        M(12.5, 8);
        L(17, 8);
        L(17, 3.5);
        M(3, 12);
        C(5, 19, 15, 19, 17, 12);
        M(7.5, 12);
        L(3, 12);
        L(3, 16.5);
        break;
    case 4:
        M(7.5, 4.8);
        L(12.8, 10);
        L(7.5, 15.2);
        break;
    case 5:
        M(4.8, 7.5);
        L(10, 12.8);
        L(15.2, 7.5);
        break;
    case 6:
        CGPathAddRoundedRect(p, &t, CGRectMake(7, 7, 10.5, 10.5), 2, 2);
        M(4.7, 13);
        L(4, 13);
        C(3, 13, 2.5, 12.5, 2.5, 11);
        L(2.5, 4.5);
        C(2.5, 3, 3.5, 2.5, 4.5, 2.5);
        L(11, 2.5);
        C(12.5, 2.5, 13, 3, 13, 4);
        L(13, 4.6);
        break;
    case 7:
        M(4, 16);
        L(16, 4);
        M(6, 4);
        L(16, 4);
        L(16, 14);
        break;
    case 8:
        CGPathAddRoundedRect(p, &t, CGRectMake(1.8, 3.2, 16.4, 13.6), 2.7, 2.7);
        M(5.2, 7.3);
        L(8.1, 10);
        L(5.2, 12.7);
        M(10.2, 12.7);
        L(14.3, 12.7);
        break;
    case 9:
        O(10, 10, 7.9);
        M(2.3, 10);
        L(17.7, 10);
        M(10, 2.2);
        C(5.3, 5.8, 5.3, 14.2, 10, 17.8);
        C(14.7, 14.2, 14.7, 5.8, 10, 2.2);
        break;
    case 10:
        M(3.8, 10.5);
        L(8.3, 15);
        L(16.4, 5.6);
        break;
    case 11:
        M(5, 5);
        L(15, 15);
        M(15, 5);
        L(5, 15);
        break;
    case 12:
        M(4, 10);
        L(16, 10);
        break;
    case 13:
        M(4, 4);
        L(11, 4);
        L(4, 11);
        L(4, 4);
        M(16, 16);
        L(9, 16);
        L(16, 9);
        L(16, 16);
        break;
    case 14:
        O(4, 10, .75);
        O(10, 10, .75);
        O(16, 10, .75);
        break;
    case 15:
        CGPathAddRoundedRect(p, &t, CGRectMake(3.8, 8, 12.4, 9.2), 2, 2);
        M(6.2, 8);
        L(6.2, 6);
        C(6.2, 1, 13.8, 1, 13.8, 6);
        L(13.8, 8);
        break;
    case 16:
        M(10, 2);
        L(17, 5);
        L(17, 9);
        C(17, 13, 14, 16, 10, 18);
        C(6, 16, 3, 13, 3, 9);
        L(3, 5);
        L(10, 2);
        M(7, 9.5);
        L(9.4, 12);
        L(13.5, 7.7);
        break;
    case 17:
        O(10, 10, 7.5);
        M(4.7, 4.7);
        L(15.3, 15.3);
        break;
    case 20:
        M(2, 6.2);
        L(7, 6.2);
        O(9.2, 6.2, 2.2);
        M(11.6, 6.2);
        L(18, 6.2);
        M(2, 14);
        L(11, 14);
        O(13.3, 14, 2.2);
        M(15.6, 14);
        L(18, 14);
        break;
    case 21:
        O(10, 10, 7.6);
        M(10, 6);
        L(10, 10.5);
        O(10, 14, .3);
        break;
    case 22:
        M(5.2, 6);
        L(1.8, 10);
        L(5.2, 14);
        M(14.8, 6);
        L(18.2, 10);
        L(14.8, 14);
        M(11.6, 3);
        L(8.4, 17);
        break;
    }
#undef M
#undef L
#undef C
#undef O
    return p;
}
